use serde_saphyr::granit_parser;
use squad_core::config::{self, Config, ConfigError, Fields, Node, Pipeline};

fn fail<T>(line: usize, msg: String) -> Result<T, ConfigError> {
    Err(ConfigError {
        file: String::new(),
        line,
        msg,
    })
}

pub fn parse(text: &str) -> Result<Config, ConfigError> {
    config::parse(node, text)
}

pub fn parse_with_pipeline(text: &str) -> Result<(Config, Pipeline), ConfigError> {
    config::parse_with_pipeline(node, text)
}

pub fn lines(text: &str) -> Result<Vec<(String, usize)>, ConfigError> {
    config::lines(node, text)
}

const NOT_IN_SUBSET: &str = "squad.yaml takes block maps, lists and one-line values";

pub fn node(text: &str) -> Result<Node, ConfigError> {
    use granit_parser::{Event, Parser, ScalarStyle, StructureStyle};
    if let Some((i, _)) = text
        .lines()
        .enumerate()
        .find(|(_, l)| l.trim_start_matches(' ').starts_with('\t'))
    {
        return fail(i + 1, "a tab in the indentation; indent with spaces".into());
    }
    let mut events = Vec::new();
    let mut docs = 0;
    let options = granit_parser::options! {
        emit_unresolved_aliases: true,
        emit_anchor_events: true,
    };
    for ev in Parser::new_from_str_with_options(text, options) {
        let (ev, span) = ev.map_err(|e| ConfigError {
            file: String::new(),
            line: e.marker().line(),
            msg: e.info(),
        })?;
        let mut no = span.start.line();
        let refused = match &ev {
            Event::DocumentStart(..) => {
                docs += 1;
                (docs > 1).then_some("a second document; one file holds one resource")
            }
            Event::Alias(_) | Event::UnresolvedAlias(_) => {
                Some("an alias (*name); write the value out")
            }
            Event::Anchor(..) => Some("an anchor (&name); write the value out"),
            Event::Scalar(_, _, _, Some(_))
            | Event::SequenceStart(_, _, Some(_))
            | Event::MappingStart(_, _, Some(_)) => {
                no = span.tag_start.map_or(no, |m| m.line());
                Some("a tag (!name); write a plain value")
            }
            Event::MappingStart(StructureStyle::Flow, ..) => {
                Some("a {} map; write it as a block map")
            }
            Event::Scalar(_, ScalarStyle::Literal | ScalarStyle::Folded, ..) => {
                no = events.last().map_or(no, |(_, key_line)| *key_line);
                Some("a multi-line string (| or >); write one line")
            }
            _ => None,
        };
        if let Some(why) = refused {
            return fail(no, format!("{why}; {NOT_IN_SUBSET}"));
        }
        if matches!(
            ev,
            Event::Scalar(..)
                | Event::SequenceStart(..)
                | Event::SequenceEnd
                | Event::MappingStart(..)
                | Event::MappingEnd
        ) {
            events.push((ev, no));
        }
    }
    let mut i = 0;
    let root = match events.is_empty() {
        true => Node::Map(Vec::new()),
        false => tree(&events, &mut i)?,
    };
    Ok(root)
}

type Events<'a> = [(granit_parser::Event<'a>, usize)];

fn tree(events: &Events, i: &mut usize) -> Result<Node, ConfigError> {
    use granit_parser::{Event, ScalarStyle};
    let (ev, no) = &events[*i];
    *i += 1;
    match ev {
        Event::Scalar(v, ScalarStyle::Plain, ..) if v == "~" || v == "null" => {
            Ok(Node::Scalar(String::new()))
        }
        Event::Scalar(v, ScalarStyle::Plain, ..) => Ok(Node::Scalar(v.to_string())),
        Event::Scalar(v, ..) => Ok(Node::Quoted(v.to_string())),
        Event::SequenceStart(..) => {
            let mut items = Vec::new();
            while !matches!(events[*i].0, Event::SequenceEnd) {
                let no = events[*i].1;
                match tree(events, i)? {
                    Node::Scalar(s) if s.is_empty() => {
                        return fail(no, "a list item is empty".into())
                    }
                    item => items.push((no, item)),
                }
            }
            *i += 1;
            Ok(Node::List(items))
        }
        Event::MappingStart(..) => {
            let mut map: Fields = Vec::new();
            while !matches!(events[*i].0, Event::MappingEnd) {
                let no = events[*i].1;
                let (Node::Scalar(k) | Node::Quoted(k)) = tree(events, i)? else {
                    return fail(no, "a key must be one plain value".into());
                };
                if map.iter().any(|(_, have, _)| *have == k) {
                    return fail(no, format!("{k} is set twice"));
                }
                let v = tree(events, i)?;
                map.push((no, k, v));
            }
            *i += 1;
            Ok(Node::Map(map))
        }
        _ => fail(*no, "unexpected YAML event".into()),
    }
}

#[cfg(test)]
mod main_judged {
    use super::*;

    const HEAD: &str = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n";

    #[test]
    fn main_judged_records_come_from_squad_yaml_else_the_defaults() {
        let own = format!("{HEAD}  records:\n    - notes/**\n    - \"*.txt\"\n");
        assert!(parse(&own).is_ok(), "{own}");
        assert_eq!(
            config::records(node, &own).unwrap().unwrap(),
            ["notes/**", "*.txt"]
        );
        let off = format!("{HEAD}  records: []\n");
        assert_eq!(config::records(node, &off).unwrap(), Some(Vec::new()));
        let none = format!("{HEAD}  workers: 2\n");
        assert_eq!(config::records(node, &none).unwrap(), None);
        assert_eq!(
            crate::ops::RECORDS,
            [
                "metrics/**",
                "runs/**",
                "reports/**",
                "queue/**",
                ".claude/squad/**",
                "llm-wiki/**",
                "*.md"
            ]
        );
        let bad = format!("{HEAD}  records:\n    k: v\n");
        assert!(parse(&bad).is_err());
    }
}
