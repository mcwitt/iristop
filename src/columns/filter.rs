use super::{ALL, Column, Job, Value};
use regex::{Regex, RegexBuilder};

/// Parse once per edit. Refreshes, sorts and cluster switches reuse the same terms.
#[derive(Default)]
pub struct Filter {
    text: String,
    terms: Vec<Term>,
}

impl std::str::FromStr for Filter {
    type Err = regex::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Ok(Self {
            text: text.into(),
            terms: text
                .split_whitespace()
                .map(Term::parse)
                .collect::<Result<_, _>>()?,
        })
    }
}

impl Filter {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn matches(&self, job: &Job) -> bool {
        self.terms.iter().all(|term| term.matches(job))
    }
}

enum Term {
    Search(Option<Column>, Pattern),
    Missing(Column),
    Compare(Column, &'static str, String),
    Never,
}

enum Pattern {
    Literal(String),
    Regex(Regex),
}

impl Pattern {
    fn parse(text: &str) -> Result<Self, regex::Error> {
        // Preserve case in the pattern itself: e.g. \D and \d mean different things.
        match text.strip_prefix('!') {
            Some(re) => RegexBuilder::new(re)
                .case_insensitive(true)
                .build()
                .map(Self::Regex),
            None => Ok(Self::Literal(text.to_lowercase())),
        }
    }

    fn matches(&self, text: &str) -> bool {
        match self {
            Self::Literal(needle) => text.to_lowercase().contains(needle),
            Self::Regex(re) => re.is_match(text),
        }
    }
}

impl Term {
    fn parse(term: &str) -> Result<Self, regex::Error> {
        // A leading ! owns the entire term, including regex syntax like (?:...).
        let Some(pos) = term
            .find([':', '!', '<', '>', '='])
            .filter(|_| !term.starts_with('!'))
        else {
            return Ok(Self::Search(None, Pattern::parse(term)?));
        };
        let (key, expr) = term.split_at(pos);
        let Some(&col) = ALL.iter().find(|col| col.key().eq_ignore_ascii_case(key)) else {
            return Ok(Self::Never);
        };
        if let Some(rhs) = expr.strip_prefix(':') {
            return Ok(if rhs == "?" {
                Self::Missing(col)
            } else {
                Self::Search(Some(col), Pattern::parse(rhs)?)
            });
        }
        for op in ["!=", "<=", ">=", "=", "<", ">"] {
            if let Some(rhs) = expr.strip_prefix(op) {
                return Ok(if rhs.is_empty() {
                    Self::Never
                } else {
                    Self::Compare(col, op, rhs.to_lowercase())
                });
            }
        }
        Ok(Self::Never)
    }

    fn matches(&self, job: &Job) -> bool {
        match self {
            Self::Search(column, pattern) => {
                let test = |col: Column| pattern.matches(&col.display(job));
                column.map_or_else(|| ALL.iter().copied().any(test), test)
            }
            Self::Missing(col) => col.value(job).is_none(),
            Self::Compare(col, op, rhs) => compare(*col, job, op, rhs),
            Self::Never => false,
        }
    }
}

fn compare(col: Column, job: &Job, op: &str, rhs: &str) -> bool {
    let order = match col.value(job) {
        Some(Value::Number(x)) => {
            let Some(y) = col.number(rhs) else {
                return false;
            };
            x.total_cmp(&y)
        }
        Some(Value::Text(s)) if op == "=" || op == "!=" => s.to_lowercase().as_str().cmp(rhs),
        None => return op == "!=",
        _ => return false,
    };
    match op {
        "=" => order.is_eq(),
        "!=" => order.is_ne(),
        ">" => order.is_gt(),
        ">=" => order.is_ge(),
        "<" => order.is_lt(),
        "<=" => order.is_le(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regex_scope_anchors_and_predicates() {
        let job = Job {
            user: "Ada".into(),
            name: "Kai-training".into(),
            category: "Trial 12".into(),
            gpus: Some(8),
            ..Default::default()
        };
        let matches = |text: &str| text.parse::<Filter>().unwrap().matches(&job);
        assert!(matches("USER:!^(ada|kai)$ gpus>=4 sm:?"));
        assert!(!matches("user:!^(ada|kai)$ gpus>8"));
        assert!(matches("!^kai"));
        assert!(!matches("user:!^kai"));
        assert!(matches(r"!^(?:trial|run)\s\d+$"));
        assert!(matches(r"category:!^\D+\d+$"));
        assert!(!matches("user:!(?-i)^ada$"));
        assert!(matches("user!=kai name:Kai-"));
        assert!(!matches("user:ada|kai"));
        assert!(matches("!"));
        for invalid in ["![", "user:!(", "gpus>0 name:!["] {
            assert!(invalid.parse::<Filter>().is_err());
        }
    }
}
