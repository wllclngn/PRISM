//! One table of a TOML file read by hand, a ticket's or a guest's: Each key
//! one its file has and each value the kind its key takes, a mistake
//! refused in the same words whichever file holds it.

use toml::{Table, Value};

/// One table of a file, each key one it knows.
pub(crate) struct Section<'a> {
    table: &'a Table,
    at: String,
}

/// What a value of the wrong kind is refused with: `at` the table as its
/// file writes it, and `kind` what the key takes.
pub(crate) fn wrong(at: &str, key: &str, v: &Value, kind: &str) -> String {
    format!("{at} {key} = {v}: write it as {kind}")
}

/// `read` into `into`, which keeps what it held where the table gave none.
pub(crate) fn set<T>(into: &mut T, read: Result<Option<T>, String>) -> Result<(), String> {
    if let Some(value) = read? {
        *into = value;
    }
    Ok(())
}

impl<'a> Section<'a> {
    /// `table`, named `at` as its file writes it, refused where it holds a
    /// key that is none of `known`, the keys a `file` has: A guest or a
    /// ticket.
    pub(crate) fn of(table: &'a Table, at: impl Into<String>, known: &[&str], file: &str) -> Result<Section<'a>, String> {
        let at = at.into();
        let mut extra: Vec<&str> = table.keys().map(String::as_str).filter(|k| !known.contains(k)).collect();
        extra.sort_unstable();
        if extra.is_empty() {
            return Ok(Section { table, at });
        }
        let keys = if extra.len() == 1 { "a key" } else { "keys" };
        Err(format!("{at} holds {keys} no {file} has, {}: Its keys are {}", extra.join(", "), known.join(", ")))
    }

    pub(crate) fn wrong(&self, key: &str, v: &Value, kind: &str) -> String {
        wrong(&self.at, key, v, kind)
    }

    fn strings(&self, key: &str, items: &[Value]) -> Result<Vec<String>, String> {
        items
            .iter()
            .map(|v| match v {
                Value::String(s) => Ok(s.clone()),
                _ => Err(self.wrong(key, v, "a string")),
            })
            .collect()
    }

    pub(crate) fn text(&self, key: &str) -> Result<Option<String>, String> {
        match self.table.get(key) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(v) => Err(self.wrong(key, v, "a string")),
        }
    }

    /// A list of strings, and none where the table holds no such key.
    pub(crate) fn list(&self, key: &str) -> Result<Vec<String>, String> {
        match self.table.get(key) {
            None => Ok(Vec::new()),
            Some(Value::Array(items)) => self.strings(key, items),
            Some(v) => Err(self.wrong(key, v, "a list of strings")),
        }
    }

    /// A string, read as a list of one, or a list of strings.
    pub(crate) fn texts(&self, key: &str) -> Result<Option<Vec<String>>, String> {
        match self.table.get(key) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(vec![s.clone()])),
            Some(Value::Array(items)) => self.strings(key, items).map(Some),
            Some(v) => Err(self.wrong(key, v, "a string or a list of strings")),
        }
    }

    pub(crate) fn int(&self, key: &str) -> Result<Option<i64>, String> {
        match self.table.get(key) {
            None => Ok(None),
            Some(Value::Integer(n)) => Ok(Some(*n)),
            Some(v) => Err(self.wrong(key, v, "a whole number")),
        }
    }

    pub(crate) fn flag(&self, key: &str) -> Result<Option<bool>, String> {
        match self.table.get(key) {
            None => Ok(None),
            Some(Value::Boolean(b)) => Ok(Some(*b)),
            Some(v) => Err(self.wrong(key, v, "true or false")),
        }
    }
}
