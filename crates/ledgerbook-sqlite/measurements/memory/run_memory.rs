//! Synthetic SQLite fixture. One process per Ledgerbook trial.
use ledgerbook::domain::{Direction, Observation, RunData, Value};
use ledgerbook::store::{record, Filter};
use ledgerbook::summary::{summarise, CompletedScan, Runs, SummaryScan};
use ledgerbook_sqlite::SqliteStore;
use std::path::PathBuf;

const ROWS: usize = 20_000;

fn row(index: usize) -> RunData {
    let metric = |name: &str, value| Observation {
        name: name.into(),
        value,
    };
    RunData {
        measurement: "synthetic".into(),
        group: Some("fixed".into()),
        recorded_at_ms: index as i64,
        conditions: [
            ("cache".into(), "cold".into()),
            ("batch".into(), format!("b{:04}", index / 500)),
        ]
        .into(),
        observations: vec![
            metric("completed", Value::Flag(true)),
            metric("mode", Value::Text("local".into())),
            metric(
                "cost",
                Value::Number {
                    value: index as f64,
                    unit: "ms".into(),
                    better: Direction::LowerIsBetter,
                },
            ),
        ],
        raw: None,
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arg = std::env::args().nth(1).expect("seed or limit");
    let filtered = arg.starts_with("filter-");
    let root = PathBuf::from(std::env::var_os("LEDGERBOOK_FIXTURE").expect("scratch directory"));
    let path = root.join(if filtered {
        "filter.sqlite"
    } else {
        "runs.sqlite"
    });
    if arg == "seed" || arg == "filter-seed" {
        let store = SqliteStore::open(&path)?;
        store.reviewed_write::<_, Box<dyn std::error::Error>>(|store| {
            for index in 0..ROWS {
                let mut data = row(index);
                if filtered {
                    data.conditions
                        .insert("cell".into(), (index % 100).to_string());
                }
                record(store, data)?;
            }
            Ok(())
        })?;
        return Ok(());
    }
    assert!(path.is_file());
    let store = SqliteStore::inspect(&path)?;
    if arg == "batch-last" {
        let filter = Filter {
            measurement: Some("synthetic".into()),
            ..Filter::default()
        };
        let last = store.latest_batch(&filter)?;
        assert_eq!(last.as_deref(), Some("b0039"));
        return Ok(());
    }
    if arg == "gated-summary" {
        let filter = Filter {
            measurement: Some("synthetic".into()),
            ..Filter::default()
        };
        let mut scan = SummaryScan::new("cost", Runs::Completed);
        let mut completed = CompletedScan::default();
        store.scan(&filter, &mut |run| {
            scan.add(run);
            completed.add(run);
        })?;
        let groups = scan.finish()?;
        let check = completed.finish();
        assert!(check.met && check.runs == ROWS);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].number.as_ref().unwrap().spread.median, 9999.5);
        return Ok(());
    }
    if arg == "list-tags" {
        let runs = store.list(&Filter::default())?;
        let ids: Vec<_> = runs.iter().map(|r| r.id).collect();
        let tags = store.tags_of_many(&ids)?;
        assert_eq!(runs.len(), ROWS);
        std::hint::black_box(&tags);
        return Ok(());
    }
    if filtered {
        let query = std::env::args().nth(2).expect("selectivity");
        let (key, value, count) = match query.as_str() {
            "rare" => ("cell", "7", ROWS / 100),
            "all" => ("cache", "cold", ROWS),
            _ => return Err("unknown selectivity".into()),
        };
        let wanted = Filter {
            conditions: [(key.into(), value.into())].into(),
            ..Filter::default()
        };
        let scan = match arg.as_str() {
            "filter-store" => wanted.clone(),
            "filter-rust" => Filter::default(),
            _ => return Err("unknown filter".into()),
        };
        let mut found = 0;
        store.scan(&scan, &mut |run| {
            if arg == "filter-store" || wanted.matches(run) {
                let expected = if query == "all" {
                    found
                } else {
                    100 * found + 7
                };
                assert_eq!(run.data.recorded_at_ms, expected as i64);
                found += 1;
            }
        })?;
        assert_eq!(found, count);
        return Ok(());
    }
    if matches!(arg.as_str(), "list" | "scan") {
        let filter = Filter::default();
        let groups = if arg == "list" {
            let runs = store.list(&filter)?;
            summarise(&runs, "cost", Runs::Completed)?
        } else {
            let mut scan = SummaryScan::new("cost", Runs::Completed);
            store.scan(&filter, &mut |run| scan.add(run))?;
            scan.finish()?
        };
        assert_eq!(groups.len(), 1);
        let result = &groups[0].number.as_ref().expect("cost is numeric").spread;
        assert_eq!(result.count, ROWS);
        assert_eq!(result.min, 0.0);
        assert_eq!(result.median, 9999.5);
        assert_eq!(result.max, 19999.0);
        return Ok(());
    }
    let limit: usize = arg.parse()?;
    let runs = store.list(&Filter {
        limit: Some(limit),
        ..Filter::default()
    })?;
    assert_eq!(runs.len(), limit);
    for (index, run) in (ROWS - limit..ROWS).zip(&runs) {
        assert_eq!(run.data.recorded_at_ms, index as i64);
        assert_eq!(run.data.observations.len(), 3);
    }
    std::hint::black_box(&runs);
    Ok(())
}
