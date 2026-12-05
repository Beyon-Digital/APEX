//! Options, taken one at a time. What no command asked for is an error, as is saying anything
//! twice.

use std::collections::BTreeMap;

/// Options that take no value.
const FLAGS: [&str; 7] = [
    "--apply",
    "--dry-run",
    "--json",
    "--no-volume",
    "--print",
    "--skip-rejected",
    "--sort",
];

pub struct Args {
    positional: Vec<String>,
    options: BTreeMap<String, Vec<String>>,
}

impl Args {
    pub fn parse(raw: impl Iterator<Item = String>) -> Result<Args, String> {
        let mut args = Args {
            positional: Vec::new(),
            options: BTreeMap::new(),
        };
        let mut raw = raw.peekable();
        while let Some(arg) = raw.next() {
            if !arg.starts_with("--") {
                args.positional.push(arg);
                continue;
            }
            let value = if FLAGS.contains(&arg.as_str()) {
                String::new()
            } else {
                raw.next_if(|value| !value.starts_with("--"))
                    .ok_or_else(|| format!("{arg} needs a value"))?
            };
            args.options.entry(arg).or_default().push(value);
        }
        Ok(args)
    }

    /// The next word that is not an option.
    pub fn word(&mut self, what: &str) -> Result<String, String> {
        if self.positional.is_empty() {
            return Err(format!("which {what}?"));
        }
        Ok(self.positional.remove(0))
    }

    pub fn all(&mut self, name: &str) -> Vec<String> {
        self.options.remove(name).unwrap_or_default()
    }

    pub fn optional(&mut self, name: &str) -> Result<Option<String>, String> {
        let mut values = self.all(name);
        if values.len() > 1 {
            return Err(format!("{name} is given twice"));
        }
        Ok(values.pop())
    }

    pub fn required(&mut self, name: &str) -> Result<String, String> {
        self.optional(name)?
            .ok_or_else(|| format!("{name} is required"))
    }

    pub fn flag(&mut self, name: &str) -> Result<bool, String> {
        Ok(self.optional(name)?.is_some())
    }

    /// Everything must have been asked for.
    pub fn finish(self) -> Result<(), String> {
        if let Some(name) = self.options.keys().next() {
            return Err(format!("{name} is unknown, or does not apply here"));
        }
        if let Some(word) = self.positional.first() {
            return Err(format!("'{word}' was not expected"));
        }
        Ok(())
    }
}
