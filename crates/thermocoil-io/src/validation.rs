use std::{
    borrow::Cow,
    collections::HashMap,
    fs::{self, File},
    io::{BufReader, Seek},
    path::{Component, Path, PathBuf},
};

use calamine::{DataRef, Xlsx, open_workbook_from_rs};
use thermocoil_core::{Error as DomainError, model::Project};
use thermocoil_solver::validation::{
    Campaign, Dataset, FORMAT, MAX_CASES, Observation, Quantity, Report, TestCase,
    port::PortDataset,
};

use crate::{Error, Result, atomic_write, load_project};

const COLUMNS: [&str; 8] = [
    "test_id",
    "source_record",
    "regime",
    "project",
    "metric",
    "measured",
    "standard_uncertainty",
    "notes",
];
const MAX_ROWS: usize = Quantity::ALL.len() * MAX_CASES;
const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_EXPANDED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_EMBEDDED_PROJECT_BYTES: u64 = 16 * 1024 * 1024;

pub struct ImportedDataset {
    pub dataset: Dataset,
    pub sources: Vec<PathBuf>,
}

fn input(message: impl Into<String>) -> Error {
    DomainError::Input(message.into()).into()
}

fn check_size(file: &File) -> Result<()> {
    if file.metadata()?.len() > MAX_BYTES {
        return Err(input("validation source exceeds 32 MiB"));
    }
    Ok(())
}

pub fn load_dataset(path: &Path) -> Result<Dataset> {
    let file = File::open(path)?;
    check_size(&file)?;
    let dataset: Dataset = serde_json::from_reader(BufReader::new(file))?;
    dataset.validate()?;
    Ok(dataset)
}

pub fn load_port_dataset(path: &Path) -> Result<PortDataset> {
    let file = File::open(path)?;
    check_size(&file)?;
    Ok(serde_json::from_reader(BufReader::new(file))?)
}

pub fn import_dataset(path: &Path, campaign: Campaign) -> Result<ImportedDataset> {
    let source = fs::canonicalize(path)?;
    let root = source
        .parent()
        .ok_or_else(|| input("table must be in a directory"))?;
    let file = File::open(&source)?;
    check_size(&file)?;
    let mut importer = Importer::new(root, campaign);
    match path
        .extension()
        .and_then(|x| x.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("csv") => {
            let mut csv = csv::ReaderBuilder::new()
                .has_headers(false)
                .trim(csv::Trim::All)
                .from_reader(file);
            for (index, row) in csv.records().enumerate() {
                let row = row?;
                importer.add(index + 1, &row.iter().collect::<Vec<_>>())?;
            }
        }
        Some("xlsx") => read_workbook(file, &mut importer)?,
        _ => return Err(input("measurements must be CSV or XLSX")),
    }
    importer.dataset.validate()?;
    Ok(ImportedDataset {
        dataset: importer.dataset,
        sources: std::iter::once(source.clone())
            .chain(importer.projects.into_keys())
            .collect(),
    })
}

struct Importer<'a> {
    root: &'a Path,
    dataset: Dataset,
    lookup: HashMap<String, (usize, PathBuf)>,
    projects: HashMap<PathBuf, (Project, u64)>,
    embedded_bytes: u64,
}

impl<'a> Importer<'a> {
    fn new(root: &'a Path, campaign: Campaign) -> Self {
        Self {
            root,
            dataset: Dataset {
                format: FORMAT.into(),
                campaign,
                cases: Vec::new(),
            },
            lookup: HashMap::new(),
            projects: HashMap::new(),
            embedded_bytes: 0,
        }
    }

    fn add(&mut self, row: usize, values: &[&str]) -> Result<()> {
        let invalid = |message: &str| input(format!("measurements row {row}: {message}"));
        if row > MAX_ROWS + 1 {
            return Err(invalid("table exceeds measurement row limit"));
        }
        if row == 1 {
            return if values == COLUMNS {
                Ok(())
            } else {
                Err(invalid(&format!("expected headers {}", COLUMNS.join(","))))
            };
        }
        let &[
            id,
            record,
            regime,
            project,
            metric,
            value,
            uncertainty,
            notes,
        ] = values
        else {
            return Err(invalid("expected eight columns"));
        };
        if [id, record, regime, project, metric, value]
            .iter()
            .any(|x| x.is_empty())
        {
            return Err(invalid(
                "test, source record, regime, project, metric and measured value are required",
            ));
        }
        let relative = Path::new(project);
        if !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(invalid(
                "project must be a relative path below the table directory",
            ));
        }
        let project_path = fs::canonicalize(self.root.join(relative))
            .map_err(|e| invalid(&format!("opening project {project:?}: {e}")))?;
        if !project_path.starts_with(self.root) {
            return Err(invalid("project resolves outside the table directory"));
        }
        let parse = |value: &str| {
            value
                .parse::<f64>()
                .map_err(|_| invalid("expected a numeric SI value"))
        };
        let observation = Observation {
            metric: metric.parse().map_err(|e| invalid(&format!("{e}")))?,
            measured: parse(value)?,
            standard_uncertainty: if uncertainty.is_empty() {
                None
            } else {
                Some(parse(uncertainty)?)
            },
        };
        let key = id.to_lowercase();
        if let Some((index, saved_path)) = self.lookup.get(&key) {
            let case = &mut self.dataset.cases[*index];
            if id != case.id
                || record != case.source_record
                || regime != case.regime
                || notes != case.notes
                || saved_path != &project_path
            {
                return Err(invalid(
                    "repeated test has inconsistent metadata or project",
                ));
            }
            if case
                .observations
                .iter()
                .any(|o| o.metric == observation.metric)
            {
                return Err(invalid("repeated metric for the same test"));
            }
            case.observations.push(observation);
        } else {
            if self.dataset.cases.len() == MAX_CASES {
                return Err(invalid("table exceeds test case limit"));
            }
            if !self.projects.contains_key(&project_path) {
                let file = File::open(&project_path)?;
                let size = file.metadata()?.len();
                if size > MAX_EMBEDDED_PROJECT_BYTES - self.embedded_bytes {
                    return Err(invalid("embedded project snapshots exceed 16 MiB"));
                }
                self.projects.insert(
                    project_path.clone(),
                    (
                        load_project(&project_path)
                            .map_err(|e| invalid(&format!("loading project {project:?}: {e}")))?,
                        size,
                    ),
                );
            }
            let (snapshot, size) = &self.projects[&project_path];
            if *size > MAX_EMBEDDED_PROJECT_BYTES - self.embedded_bytes {
                return Err(invalid("embedded project snapshots exceed 16 MiB"));
            }
            self.embedded_bytes += size;
            self.lookup
                .insert(key, (self.dataset.cases.len(), project_path.clone()));
            self.dataset.cases.push(TestCase {
                id: id.into(),
                source_record: record.into(),
                regime: regime.into(),
                notes: notes.into(),
                project: snapshot.clone(),
                observations: vec![observation],
            });
        }
        Ok(())
    }
}

fn read_workbook(mut file: File, importer: &mut Importer<'_>) -> Result<()> {
    let archive = zip::ZipArchive::new(BufReader::new(&file))?;
    let expanded = archive.decompressed_size().unwrap_or(u128::MAX);
    if expanded > u128::from(MAX_EXPANDED_BYTES) {
        return Err(input("XLSX content exceeds 64 MiB"));
    }
    drop(archive);
    file.rewind()?;
    let workbook_error = |e: calamine::XlsxError| input(format!("measurements workbook: {e}"));
    let mut workbook: Xlsx<_> =
        open_workbook_from_rs(BufReader::new(file)).map_err(workbook_error)?;
    let mut cells = workbook
        .worksheet_cells_reader("Measurements")
        .map_err(workbook_error)?;
    let mut columns: [String; COLUMNS.len()] = Default::default();
    let mut occupied = [false; COLUMNS.len()];
    let mut loaded = false;
    let mut row = 1;
    let flush = |importer: &mut Importer<'_>, row: usize, c: &[String; COLUMNS.len()]| {
        importer.add(row, &c.each_ref().map(|s| s.trim()))
    };
    while let Some(cell) = cells
        .next_cell_with_formula_metadata()
        .map_err(workbook_error)?
    {
        if cell.formula.is_some() {
            return Err(input(
                "measurements workbook contains a formula. Paste values in the Measurements sheet",
            ));
        }
        if cell.value == DataRef::Empty {
            continue;
        }
        let index = cell.pos.0 as usize + 1;
        let column = cell.pos.1 as usize;
        if index > MAX_ROWS + 1 || column >= COLUMNS.len() || index < row {
            return Err(input("measurement cells fall outside the supported table"));
        }
        if index > row {
            flush(importer, row, &columns)?;
            columns.iter_mut().for_each(String::clear);
            occupied.fill(false);
            row = index;
        }
        if occupied[column] {
            return Err(input("measurements workbook repeats a cell position"));
        }
        occupied[column] = true;
        columns[column] = match cell.value {
            DataRef::String(value) => value,
            DataRef::SharedString(value) => value.into(),
            DataRef::Int(value) if matches!(column, 5 | 6) => value.to_string(),
            DataRef::Float(value) if matches!(column, 5 | 6) => value.to_string(),
            _ => {
                return Err(input(format!(
                    "unexpected cell type in Measurements row {row}, column {}",
                    column + 1
                )));
            }
        };
        loaded = true;
    }
    if loaded {
        flush(importer, row, &columns)?;
    }
    Ok(())
}

pub fn write_comparisons(path: &Path, report: &Report) -> Result<()> {
    #[derive(serde::Serialize)]
    struct Row<'a> {
        stage: &'a str,
        evidence: thermocoil_solver::validation::Evidence,
        scope: Option<thermocoil_solver::validation::ComparisonScope>,
        campaign: Cow<'a, str>,
        test: Cow<'a, str>,
        source_record: Cow<'a, str>,
        regime: Cow<'a, str>,
        model: &'a str,
        airside_model: &'a str,
        metric: &'a str,
        measured: f64,
        standard_uncertainty: Option<f64>,
        predicted: Option<f64>,
        signed_error: Option<f64>,
        absolute_error: Option<f64>,
        relative_error: Option<f64>,
        in_tolerance: Option<bool>,
        within_standard_uncertainty: Option<bool>,
        rating_failure: Option<Cow<'a, str>>,
    }
    atomic_write(path, |file| {
        let mut csv = csv::Writer::from_writer(file);
        for (stage, report) in report.stages().into_iter().flatten() {
            for test in &report.tests {
                for c in &test.comparisons {
                    csv.serialize(Row {
                        stage,
                        evidence: report.campaign.evidence,
                        scope: report.campaign.scope,
                        campaign: spreadsheet_text(&report.campaign.id),
                        test: spreadsheet_text(&test.id),
                        source_record: spreadsheet_text(&test.source_record),
                        regime: spreadsheet_text(&test.regime),
                        model: test.model_version.unwrap_or(test.model),
                        airside_model: test.airside_model,
                        metric: c.observation.metric.key(),
                        measured: c.observation.measured,
                        standard_uncertainty: c.observation.standard_uncertainty,
                        predicted: c.predicted,
                        signed_error: c.error,
                        absolute_error: c.absolute_error,
                        relative_error: c.relative_error,
                        in_tolerance: c.in_tolerance,
                        within_standard_uncertainty: c.in_standard_uncertainty,
                        rating_failure: test.failure.as_deref().map(spreadsheet_text),
                    })?;
                }
            }
        }
        csv.flush()?;
        Ok(())
    })
}

fn spreadsheet_text(value: &str) -> Cow<'_, str> {
    if value.starts_with(['\t', '\r', '\n']) || value.trim_start().starts_with(['=', '+', '-', '@'])
    {
        Cow::Owned(format!("'{value}"))
    } else {
        Cow::Borrowed(value)
    }
}
