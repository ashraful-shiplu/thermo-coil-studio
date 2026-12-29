use std::{fs, io::Write, path::Path};

use thermocoil_io::{
    validation::{import_dataset, load_dataset},
    write_json,
};
use thermocoil_solver::validation::Campaign;
use zip::{ZipWriter, write::SimpleFileOptions};

const CAMPAIGN: &str = include_str!("../../../examples/validation/holdout-campaign.json");
const CSV: &str = include_str!("../../../examples/validation/holdout.csv");
const PROJECT: &str = include_str!("../../../examples/validation/holdout-1.thermocoil.json");
const CONTENT: &str = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#;
const ROOT: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
const WORKBOOK: &str = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Measurements" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
const RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;

fn workbook(path: &Path, formula: bool) {
    let mut xml = String::from(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    for (index, line) in CSV.lines().enumerate() {
        let row = index + 1;
        xml.push_str(&format!("<row r=\"{row}\">"));
        for (col, data) in line.split(',').enumerate() {
            if data.is_empty() {
                continue;
            }
            let address = format!("{}{row}", char::from(b'A' + col as u8));
            if index > 0 && matches!(col, 5 | 6) {
                let formula = if formula && row == 2 && col == 5 {
                    "<f>1+1</f>"
                } else {
                    ""
                };
                xml.push_str(&format!("<c r=\"{address}\">{formula}<v>{data}</v></c>"));
            } else {
                xml.push_str(&format!(
                    "<c r=\"{address}\" t=\"inlineStr\"><is><t>{data}</t></is></c>"
                ));
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData></worksheet>");
    let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
    for (path, content) in [
        ("[Content_Types].xml", CONTENT),
        ("_rels/.rels", ROOT),
        ("xl/workbook.xml", WORKBOOK),
        ("xl/_rels/workbook.xml.rels", RELS),
        ("xl/worksheets/sheet1.xml", &xml),
    ] {
        zip.start_file(path, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn analytical_csv_and_xlsx_import_match_and_preserve_provenance() {
    let root = std::env::temp_dir().join(format!(
        "thermocoil-experiment-import-{}",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap();
    let project = root.join("holdout-1.thermocoil.json");
    let csv = root.join("input.csv");
    let xlsx = root.join("input.xlsx");
    let snapshot = root.join("input.json");
    fs::write(&project, PROJECT).unwrap();
    fs::write(&csv, CSV).unwrap();
    workbook(&xlsx, false);
    let campaign = || serde_json::from_str::<Campaign>(CAMPAIGN).unwrap();
    let from_csv = import_dataset(&csv, campaign()).unwrap();
    let from_xlsx = import_dataset(&xlsx, campaign()).unwrap();
    assert_eq!(from_csv.dataset, from_xlsx.dataset);
    assert_eq!(from_csv.sources.len(), 2);
    write_json(&snapshot, &from_csv.dataset).unwrap();
    assert_eq!(load_dataset(&snapshot).unwrap(), from_csv.dataset);
    workbook(&xlsx, true);
    let error = import_dataset(&xlsx, campaign()).err().unwrap().to_string();
    assert!(error.contains("contains a formula"));
    fs::write(
        &csv,
        CSV.replace("holdout-1.thermocoil.json", "../holdout-1.thermocoil.json"),
    )
    .unwrap();
    assert!(import_dataset(&csv, campaign()).is_err());
    for file in [project, csv, xlsx, snapshot] {
        fs::remove_file(file).unwrap();
    }
    fs::remove_dir(root).unwrap();
}
