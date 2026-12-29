use std::io::{self, Seek, Write};

use thermocoil_solver::{CondenserZone, EvaporatorZone};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use crate::Result;

use super::markup;

const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const CONTENT: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
pub(super) const PROJECT_PART: &str = "thermocoil/project.json";
pub(super) const DATA_ROWS: usize = 1_048_575;

pub(in crate::report) struct Workbook<W: Write + Seek> {
    zip: ZipWriter<W>,
    sheets: Vec<String>,
}

pub(crate) struct Sheet<'a> {
    writer: &'a mut dyn Write,
    buffer: Vec<u8>,
    rows: usize,
}

pub(crate) enum Cell<'a> {
    Text(&'a str),
    Number(f64),
    Empty,
}

pub(crate) trait ToCell {
    fn cell(&self) -> Cell<'_>;
}

impl ToCell for f64 {
    fn cell(&self) -> Cell<'_> {
        Cell::Number(*self)
    }
}
impl ToCell for u32 {
    fn cell(&self) -> Cell<'_> {
        Cell::Number(f64::from(*self))
    }
}
impl ToCell for &str {
    fn cell(&self) -> Cell<'_> {
        Cell::Text(self)
    }
}
impl<T: ToCell> ToCell for Option<T> {
    fn cell(&self) -> Cell<'_> {
        self.as_ref().map_or(Cell::Empty, ToCell::cell)
    }
}
impl ToCell for CondenserZone {
    fn cell(&self) -> Cell<'_> {
        Cell::Text(match self {
            Self::Desuperheating => "desuperheating",
            Self::CondensingRegimeI => "condensing_regime_i",
            // Match Serde's snake-case spelling used by the existing CSV table.
            Self::CondensingRegimeII => "condensing_regime_i_i",
            Self::CondensingRegimeIII => "condensing_regime_i_i_i",
            Self::CondensingPort => "condensing_port",
            Self::CondensingGrooved => "condensing_grooved",
            Self::Subcooling => "subcooling",
        })
    }
}
impl ToCell for EvaporatorZone {
    fn cell(&self) -> Cell<'_> {
        Cell::Text(match self {
            Self::Subcooled => "subcooled",
            Self::PreDryout => "pre_dryout",
            Self::BoilingGrooved => "boiling_grooved",
            Self::Annular => "annular",
            Self::PartialDryout => "partial_dryout",
            Self::Mist => "mist",
            Self::Superheated => "superheated",
        })
    }
}

impl<W: Write + Seek> Workbook<W> {
    pub(super) fn new(writer: W) -> Self {
        Self {
            zip: ZipWriter::new(writer),
            sheets: Vec::new(),
        }
    }

    fn part(&mut self, name: &str) -> Result<()> {
        self.zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        )?;
        Ok(())
    }

    pub(super) fn project(&mut self, project: &thermocoil_core::model::Project) -> Result<()> {
        self.part(PROJECT_PART)?;
        serde_json::to_writer(&mut self.zip, project)?;
        Ok(())
    }

    pub(super) fn worksheet(
        &mut self,
        name: &str,
        headers: &[&str],
        rows: impl FnOnce(&mut Sheet<'_>) -> Result<()>,
    ) -> Result<()> {
        self.sheets.push(name.into());
        self.part(&format!("xl/worksheets/sheet{}.xml", self.sheets.len()))?;
        write!(
            self.zip,
            "{XML}<worksheet xmlns=\"{MAIN}\"><sheetViews><sheetView workbookViewId=\"0\"><pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/></sheetView></sheetViews><cols>"
        )?;
        for (index, header) in headers.iter().enumerate() {
            let col = index + 1;
            let width = if headers.len() == 2 {
                43
            } else {
                (header.len() + 3).clamp(12, 38)
            };
            write!(
                self.zip,
                "<col min=\"{col}\" max=\"{col}\" width=\"{width}\" customWidth=\"1\"/>"
            )?;
        }
        write!(self.zip, "</cols><sheetData>")?;
        let mut sheet = Sheet {
            writer: &mut self.zip,
            buffer: Vec::with_capacity(4096),
            rows: 0,
        };
        sheet.row(&headers.iter().map(|v| Cell::Text(v)).collect::<Vec<_>>())?;
        rows(&mut sheet)?;
        let row_count = sheet.rows;
        let mut label = [0; 3];
        let final_column = column_name(headers.len(), &mut label);
        write!(
            self.zip,
            "</sheetData><autoFilter ref=\"A1:{final_column}{row_count}\"/></worksheet>"
        )?;
        Ok(())
    }

    pub(super) fn table<T>(
        &mut self,
        name: &str,
        headers: &[&str],
        data: &[T],
        record: impl Fn(&mut Sheet<'_>, &T) -> Result<()>,
    ) -> Result<()> {
        for (i, chunk) in data.chunks(DATA_ROWS).enumerate() {
            let title = if i == 0 {
                name.to_owned()
            } else {
                format!("{name} {}", i + 1)
            };
            self.worksheet(&title, headers, |sheet| {
                for item in chunk {
                    record(sheet, item)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<()> {
        self.part("[Content_Types].xml")?;
        write!(
            self.zip,
            "{XML}<Types xmlns=\"{CONTENT}\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"json\" ContentType=\"application/json\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>"
        )?;
        for id in 1..=self.sheets.len() {
            write!(
                self.zip,
                "<Override PartName=\"/xl/worksheets/sheet{id}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
            )?;
        }
        write!(self.zip, "</Types>")?;
        self.part("_rels/.rels")?;
        write!(
            self.zip,
            "{XML}<Relationships xmlns=\"{PACKAGE}\"><Relationship Id=\"rId1\" Type=\"{OFFICE}/officeDocument\" Target=\"xl/workbook.xml\"/><Relationship Id=\"rId2\" Type=\"https://thermocoil.studio/schema/relationships/project\" Target=\"{PROJECT_PART}\"/></Relationships>"
        )?;
        self.part("xl/workbook.xml")?;
        write!(
            self.zip,
            "{XML}<workbook xmlns=\"{MAIN}\" xmlns:r=\"{OFFICE}\"><bookViews><workbookView/></bookViews><sheets>"
        )?;
        for (index, name) in self.sheets.iter().enumerate() {
            let id = index + 1;
            write!(
                self.zip,
                "<sheet name=\"{name}\" sheetId=\"{id}\" r:id=\"rId{id}\"/>"
            )?;
        }
        write!(self.zip, "</sheets></workbook>")?;
        self.part("xl/_rels/workbook.xml.rels")?;
        write!(self.zip, "{XML}<Relationships xmlns=\"{PACKAGE}\">")?;
        for id in 1..=self.sheets.len() {
            write!(
                self.zip,
                "<Relationship Id=\"rId{id}\" Type=\"{OFFICE}/worksheet\" Target=\"worksheets/sheet{id}.xml\"/>"
            )?;
        }
        write!(
            self.zip,
            "<Relationship Id=\"rId{}\" Type=\"{OFFICE}/styles\" Target=\"styles.xml\"/></Relationships>",
            self.sheets.len() + 1
        )?;
        self.part("xl/styles.xml")?;
        write!(
            self.zip,
            "{XML}<styleSheet xmlns=\"{MAIN}\">{}",
            include_str!("xlsx_styles.xml")
        )?;
        self.zip.finish()?;
        Ok(())
    }
}

impl Sheet<'_> {
    pub(crate) fn row(&mut self, cells: &[Cell<'_>]) -> Result<()> {
        self.rows += 1;
        if self.rows > DATA_ROWS + 1 || cells.len() > 16_384 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "worksheet dimensions exceed the XLSX limit",
            )
            .into());
        }
        self.buffer.clear();
        let style = if self.rows == 1 { " s=\"1\"" } else { "" };
        write!(self.buffer, "<row r=\"{}\">", self.rows)?;
        for (i, cell) in cells.iter().enumerate() {
            if matches!(cell, Cell::Empty) {
                continue;
            }
            let mut column = [0_u8; 3];
            let name = column_name(i + 1, &mut column);
            write!(self.buffer, "<c r=\"{name}{}\"{style}", self.rows)?;
            match cell {
                Cell::Text(value) => {
                    self.buffer
                        .write_all(b" t=\"inlineStr\"><is><t xml:space=\"preserve\">")?;
                    let end = value
                        .char_indices()
                        .scan(0, |units, (index, ch)| {
                            *units += ch.len_utf16();
                            Some((index, *units))
                        })
                        .find_map(|(index, units)| (units > 32_767).then_some(index))
                        .unwrap_or(value.len());
                    markup(&mut self.buffer, &value[..end])?;
                    self.buffer.write_all(b"</t></is></c>")?;
                }
                Cell::Number(value) if value.is_finite() => {
                    write!(self.buffer, "><v>{value}</v></c>")?
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "nonfinite report cell",
                    )
                    .into());
                }
            }
        }
        self.buffer.write_all(b"</row>")?;
        self.writer.write_all(&self.buffer)?;
        Ok(())
    }
}

fn column_name(mut number: usize, buffer: &mut [u8; 3]) -> &str {
    let mut start = buffer.len();
    while number > 0 {
        start -= 1;
        number -= 1;
        buffer[start] = b'A' + (number % 26) as u8;
        number /= 26;
    }
    std::str::from_utf8(&buffer[start..]).expect("ASCII column name")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn illustrative_phase_zone_labels_match_existing_csv_serialization() {
        fn check(s: impl serde::Serialize + ToCell) {
            let Cell::Text(name) = s.cell() else {
                panic!("expected zone text");
            };
            assert_eq!(serde_json::to_value(&s).unwrap(), name);
        }
        for s in [
            CondenserZone::Desuperheating,
            CondenserZone::CondensingRegimeI,
            CondenserZone::CondensingRegimeII,
            CondenserZone::CondensingRegimeIII,
            CondenserZone::CondensingPort,
            CondenserZone::CondensingGrooved,
            CondenserZone::Subcooling,
        ] {
            check(s);
        }
        for s in [
            EvaporatorZone::BoilingGrooved,
            EvaporatorZone::Annular,
            EvaporatorZone::PartialDryout,
            EvaporatorZone::Mist,
            EvaporatorZone::Superheated,
        ] {
            check(s);
        }
    }
}
