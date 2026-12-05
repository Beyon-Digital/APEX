//! `apex-data retain`. A dry run unless told to apply.

use crate::args::Args;
use crate::{duration, json_line, open_store, Failure};
use apex_data::{RetentionRule, Time};
use serde_json::json;
use std::io::Write;

pub fn run(mut args: Args, out: &mut dyn Write) -> Result<u8, Failure> {
    let root = args.word("store")?;
    let rule = RetentionRule {
        source: args.required("--source")?,
        keep_for: args.optional("--keep")?.map(|k| duration(&k)).transpose()?,
        max_bytes: args
            .optional("--max-bytes")?
            .map(|text| {
                text.parse()
                    .map_err(|_| format!("--max-bytes is a whole number, not '{text}'"))
            })
            .transpose()?,
    };
    let apply = args.flag("--apply")?;
    let json = args.flag("--json")?;
    args.finish()?;
    let store = open_store(&root)?;
    let plan = store.plan_retention(&[rule], Time::from(std::time::SystemTime::now()))?;
    if apply {
        store.apply_retention(&plan)?;
    }
    if json {
        json_line(out, &json!({ "applied": apply, "plan": plan }))?;
        return Ok(0);
    }
    if !apply {
        writeln!(out, "dry run: nothing is removed without --apply")?;
    }
    let verb = if apply { "removed" } else { "would remove" };
    for one in &plan.remove {
        writeln!(
            out,
            "{verb} segment {} of {} ({} bytes, newest {}): {}",
            one.segment,
            one.source,
            one.bytes,
            one.newest.to_rfc3339(),
            one.reason
        )?;
    }
    for one in &plan.keep {
        writeln!(
            out,
            "keeps segment {} of {} ({} bytes): {}",
            one.segment, one.source, one.bytes, one.reason
        )?;
    }
    let bytes: u64 = plan.remove.iter().map(|one| one.bytes).sum();
    writeln!(out, "{verb} {} segments, {bytes} bytes", plan.remove.len())?;
    Ok(0)
}
