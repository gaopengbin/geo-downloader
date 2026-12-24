use crate::{absolute, auth, options, required, sources};
use chrono::NaiveDate;
use geod_core::{config::TileSource, pipeline, wayback, wayback_metadata};
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::Duration};

type Catalog = BTreeMap<String, (String, wayback::WaybackReleaseRaw)>;

fn date(raw: &str) -> Result<&str, String> {
    if raw.len() != 10 || NaiveDate::parse_from_str(raw, "%Y-%m-%d").is_err() {
        return Err("Expected a valid YYYY-MM-DD release date".into());
    }
    Ok(raw)
}
async fn catalog() -> Result<Catalog, String> {
    let mut entries = Catalog::new();
    for (id, release) in wayback::fetch_releases_raw(None).await? {
        let Some(day) = release
            .item_title
            .strip_prefix("World Imagery (Wayback ")
            .and_then(|v| v.strip_suffix(')'))
        else {
            continue;
        };
        if id.parse::<u32>().is_ok() && date(day).is_ok() {
            entries.insert(day.to_string(), (id, release));
        }
    }
    if entries.is_empty() {
        return Err("Wayback release catalog is empty".into());
    }
    Ok(entries)
}
pub async fn source(day: &str) -> Result<TileSource, String> {
    let day = date(day)?;
    let (id, _) = catalog()
        .await?
        .remove(day)
        .ok_or("Unknown Wayback release date. Run geod wayback versions")?;
    let mut source = wayback::make_tile_source(&id, day);
    source.attribution = format!("© Esri · World Imagery Wayback release {day} ({id})");
    Ok(source)
}
fn bounds(raw: &str) -> Result<[f64; 4], String> {
    let b: [f64; 4] =
        serde_json::from_str(&format!("[{raw}]")).map_err(|_| "Expected west,south,east,north")?;
    if b[0] < -180.
        || b[2] > 180.
        || b[1] < -85.05112878
        || b[3] > 85.05112878
        || b[0] >= b[2]
        || b[1] >= b[3]
        || b[2] - b[0] > 1.
        || b[3] - b[1] > 1.
    {
        return Err("Select an ordered WGS84 region no larger than 1° per side".into());
    }
    Ok(b)
}
pub async fn run(args: &[String]) -> Result<Value, String> {
    let Some((action, args)) = args.split_first() else {
        return Err("Use wayback versions, scan or batch".into());
    };
    let scan = match action.as_str() {
        "versions" => false,
        "scan" => true,
        "batch" => return batch(args).await,
        _ => return Err("Use wayback versions, scan or batch".into()),
    };
    let opts = if scan {
        options(args, &["--bounds", "--zoom", "--from", "--to", "--limit"])?
    } else {
        options(args, &["--from", "--to", "--limit"])?
    };
    let from = opts
        .get("--from")
        .map(|s| date(s))
        .transpose()?
        .unwrap_or("0001-01-01");
    let to = opts
        .get("--to")
        .map(|s| date(s))
        .transpose()?
        .unwrap_or("9999-12-31");
    let max = if scan { 32 } else { 1000 };
    let limit = opts
        .get("--limit")
        .map(|v| v.parse::<usize>())
        .transpose()
        .map_err(|_| "Invalid limit")?
        .unwrap_or(if scan { 8 } else { max });
    if from > to || limit == 0 || limit > max {
        return Err(format!("Use ordered dates and a limit of 1..{max}"));
    }
    let region = if scan {
        let zoom = required(&opts, "--zoom")?
            .parse::<u32>()
            .map_err(|_| "Invalid zoom")?;
        if zoom > 19 {
            return Err("Wayback zoom must be 0..19".into());
        }
        Some((bounds(required(&opts, "--bounds")?)?, zoom))
    } else {
        None
    };
    let mut rows: Vec<_> = catalog()
        .await?
        .into_iter()
        .rev()
        .filter(|(day, _)| day.as_str() >= from && day.as_str() <= to)
        .collect();
    let total = rows.len();
    rows.truncate(limit);
    let Some((bbox, zoom)) = region else {
        let versions: Vec<_> = rows
            .into_iter()
            .map(|(day, (id, r))| json!({"date":day,"id":id,"layerId":r.layer_identifier}))
            .collect();
        return Ok(
            json!({"ok":true,"sourceId":"wayback","total":total,"versions":versions,"dateType":"release","offlineRightsRequired":true}),
        );
    };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let mut tasks = tokio::task::JoinSet::new();
    let mut records = BTreeMap::new();
    let size = rows.len();
    while !rows.is_empty() || !tasks.is_empty() {
        while tasks.len() < 4 && !rows.is_empty() {
            let (day, (id, release)) = rows.pop().unwrap();
            let client = client.clone();
            tasks.spawn(async move {
                let result =
                    wayback_metadata::release_footprints(&client, &release, &id, &day, &bbox, zoom)
                        .await;
                (day, id, result)
            });
        }
        let (day, id, result) = tasks
            .join_next()
            .await
            .unwrap()
            .map_err(|e| e.to_string())?;
        let mut features = Vec::new();
        let status = match result {
            Err(_) => "unavailable",
            Ok(items) if items.is_empty() => "noDatedCoverage",
            Ok(items) => {
                for fp in items {
                    features.push((
                        fp.geometry_hash,
                        fp.capture_date_str,
                        fp.source_name,
                        fp.resolution_m.to_bits(),
                    ));
                }
                features.sort();
                features.dedup();
                "ok"
            }
        };
        records.insert(day, (id, status, features));
        eprintln!(
            "{}",
            json!({"phase":"metadata","completed":records.len(),"total":size})
        );
    }
    let mut previous = None;
    let mut results = Vec::new();
    let mut unavailable = 0;
    for (day, (id, status, features)) in records {
        let valid = status == "ok";
        if status == "unavailable" {
            unavailable += 1;
        }
        let changed = if valid {
            previous.as_ref().map(|old| old != &features)
        } else {
            None
        };
        let mut sources:Vec<_>=features.iter().map(|(_,capture,name,res)|json!({"captureDate":capture,"provider":name,"resolutionM":f64::from_bits(*res)})).collect();
        sources.sort_by_cached_key(Value::to_string);
        sources.dedup();
        results
            .push(json!({"date":day,"id":id,"status":status,"changed":changed,"sources":sources}));
        previous = valid.then_some(features);
    }
    if size > 0 && unavailable == size {
        return Err("WAYBACK_UNAVAILABLE: no metadata service responded successfully".into());
    }
    Ok(
        json!({"ok":true,"releases":results,"total":total,"truncated":size<total,"unavailable":unavailable,"comparison":"Coverage metadata relative to previous selected release, not pixel differences. Null means unknown."}),
    )
}

async fn batch(args: &[String]) -> Result<Value, String> {
    let opts = options(args, &["--request", "--dates", "--out", "--work-dir"])?;
    let dates = required(&opts, "--dates")?
        .split(',')
        .map(date)
        .collect::<Result<Vec<_>, _>>()?;
    if dates.is_empty()
        || dates.len() > 12
        || dates.iter().collect::<std::collections::HashSet<_>>().len() != dates.len()
    {
        return Err("Use 1..12 distinct release dates".into());
    }
    let path = absolute(required(&opts, "--request")?)?;
    let out = absolute(required(&opts, "--out")?)?;
    let work = opts.get("--work-dir").map(|p| absolute(p)).transpose()?;
    let mut jobs = Vec::new();
    for day in dates {
        if out.join(day).exists() {
            return Err(format!("Output for {day} already exists"));
        }
        let req = sources::read_request(&path, Some("wayback"), Some(day), true).await?;
        pipeline::plan_local(&req)?;
        auth::require_request(&req).await?;
        jobs.push((day, req));
    }
    let mut results = Vec::new();
    for (day, req) in jobs {
        let dest = out.join(day);
        let cache = work.as_ref().map(|p| p.join(day));
        let result = pipeline::fetch_local_with_work_dir(
            req,
            path.parent().ok_or("Invalid request path")?,
            &dest,
            cache.as_deref(),
        )
        .await;
        match result{
            Ok(manifest)=>results.push(json!({"date":day,"bundleDir":dest,"manifestPath":dest.join("manifest.json"),"manifest":manifest})),
            Err(e)=>results.push(json!({"date":day,"error":e})),
        }
    }
    let failures = results.iter().filter(|r| r.get("error").is_some()).count();
    if failures == results.len() {
        return Err(format!(
            "All Wayback downloads failed: {}",
            results[0]["error"]
        ));
    }
    Ok(json!({"ok":true,"failed":failures,"results":results}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_dates_and_regions() {
        assert!(date("2026-02-29").is_err());
        assert!(date("2024-02-29").is_ok());
        assert!(bounds("116,39,116.1,39.2").is_ok());
        assert!(bounds("0,0,180,90").is_err());
        assert!(bounds("1,2,1,3").is_err());
    }
}
