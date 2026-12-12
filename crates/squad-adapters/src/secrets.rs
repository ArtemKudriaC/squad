const LOCAL_ROOTS: [&str; 4] = ["/Users/", "/private/", "/tmp/", "/var/"];

pub fn local_files(said: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in said.char_indices().chain([(said.len(), ' ')]) {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                let w: &str = &said[s..i];
                if LOCAL_ROOTS
                    .iter()
                    .any(|r| w.starts_with(r) && w.len() > r.len())
                {
                    out.push(w.to_string());
                }
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    out
}

fn ascii_w(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn span(b: &[u8], from: usize, ok: impl Fn(u8) -> bool) -> usize {
    b.get(from..)
        .map_or(0, |r| r.iter().take_while(|c| ok(**c)).count())
}

fn token(b: &[u8], i: usize, prefix: &[u8], ok: impl Fn(u8) -> bool, min: usize) -> bool {
    (i == 0 || !ascii_w(b[i - 1]))
        && b[i..].starts_with(prefix)
        && span(b, i + prefix.len(), ok) >= min
}

fn alnum(c: u8) -> bool {
    c.is_ascii_alphanumeric()
}

fn alnum_dash(c: u8) -> bool {
    alnum(c) || c == b'_' || c == b'-'
}

fn telegram(b: &[u8], i: usize) -> bool {
    if i > 0 && b[i - 1].is_ascii_digit() {
        return false;
    }
    let digits = span(b, i, |c| c.is_ascii_digit());
    (8..=10).contains(&digits)
        && b.get(i + digits) == Some(&b':')
        && span(b, i + digits + 1, alnum_dash) == 35
}

fn private_key(b: &[u8], i: usize) -> bool {
    const HEAD: &[u8] = b"-----BEGIN ";
    if !b[i..].starts_with(HEAD) {
        return false;
    }
    let from = i + HEAD.len();
    let run = span(b, from, |c| c.is_ascii_uppercase() || c == b' ');
    (from..=from + run).any(|j| b[j..].starts_with(b"PRIVATE KEY-----"))
}

fn credential(lower: &[u8], i: usize) -> bool {
    if i > 0 && ascii_w(lower[i - 1]) || !matches!(lower[i], b'p' | b's' | b'a') {
        return false;
    }
    let names: [&[u8]; 3] = [b"password", b"passwd", b"secret"];
    let joined: [(&[u8], &[u8]); 4] = [
        (b"api", b"key"),
        (b"auth", b"token"),
        (b"access", b"token"),
        (b"private", b"key"),
    ];
    let mut ends: Vec<usize> = names
        .iter()
        .filter(|n| lower[i..].starts_with(n))
        .map(|n| i + n.len())
        .collect();
    for (a, z) in joined {
        if lower[i..].starts_with(a) {
            let mut at = i + a.len();
            for skip in [0, 1] {
                if skip == 1 && !matches!(lower.get(at), Some(b'_' | b'-')) {
                    break;
                }
                at += skip;
                if lower[at..].starts_with(z) {
                    ends.push(at + z.len());
                }
            }
        }
    }
    ends.into_iter().any(|e| {
        if lower.get(e).is_some_and(|c| ascii_w(*c)) {
            return false;
        }
        let mut at = e + usize::from(matches!(lower.get(e), Some(b'\'' | b'"')));
        at += span(lower, at, |c| c.is_ascii_whitespace());
        if !matches!(lower.get(at), Some(b':' | b'=')) {
            return false;
        }
        at += 1;
        at += span(lower, at, |c| c.is_ascii_whitespace());
        if !matches!(lower.get(at), Some(b'\'' | b'"')) {
            return false;
        }
        let run = span(lower, at + 1, |c| alnum(c) || b"+/_=-".contains(&c));
        run >= 16 && matches!(lower.get(at + 1 + run), Some(b'\'' | b'"'))
    })
}

pub fn secret_kinds(body: &str) -> Vec<&'static str> {
    let b = body.as_bytes();
    let lower = body.to_ascii_lowercase();
    let lower = lower.as_bytes();
    type Rule<'a> = (&'static str, Box<dyn Fn(usize) -> bool + 'a>);
    let at = |prefix: &'static [u8], ok: fn(u8) -> bool, min| move |i| token(b, i, prefix, ok, min);
    let rules: Vec<Rule> = vec![
        ("telegram-bot-token", Box::new(|i| telegram(b, i))),
        ("anthropic/openai-key", Box::new(at(b"sk-", alnum_dash, 20))),
        (
            "github-token",
            Box::new(|i| {
                b"pousr"
                    .iter()
                    .any(|k| token(b, i, &[b'g', b'h', *k, b'_'], alnum, 30))
            }),
        ),
        ("gitlab-token", Box::new(at(b"glpat-", alnum_dash, 20))),
        (
            "slack-token",
            Box::new(|i| {
                b"abprs".iter().any(|k| {
                    token(
                        b,
                        i,
                        &[b'x', b'o', b'x', *k, b'-'],
                        |c| alnum(c) || c == b'-',
                        10,
                    )
                })
            }),
        ),
        (
            "aws-access-key",
            Box::new(|i| {
                let upper = |c: u8| c.is_ascii_digit() || c.is_ascii_uppercase();
                token(b, i, b"AKIA", upper, 16)
                    && !b.get(i + 20).is_some_and(|c| ascii_w(*c))
                    && span(b, i + 4, upper) == 16
            }),
        ),
        (
            "github-fine-grained-token",
            Box::new(at(b"github_pat_", ascii_w, 20)),
        ),
        (
            "stripe-key",
            Box::new(|i| {
                token(b, i, b"sk_live_", alnum, 16)
                    || token(b, i, b"rk_live_", alnum, 16)
                    || token(b, i, b"whsec_", alnum, 16)
            }),
        ),
        ("google-api-key", Box::new(at(b"AIza", alnum_dash, 30))),
        (
            "google-oauth-secret",
            Box::new(at(b"GOCSPX-", |c| ascii_w(c) || c == b'-', 16)),
        ),
        ("npm-token", Box::new(at(b"npm_", alnum, 30))),
        ("private-key", Box::new(|i| private_key(b, i))),
        ("credential-literal", Box::new(|i| credential(lower, i))),
    ];
    rules
        .into_iter()
        .filter(|(_, hit)| (0..b.len()).any(hit))
        .map(|(k, _)| k)
        .collect()
}

pub fn scrub(text: &str) -> String {
    let removed = "[secret removed]";
    let line = |l: &str| {
        if secret_kinds(l).is_empty() {
            return l.to_string();
        }
        let words: Vec<&str> = l
            .split(' ')
            .map(|w| match secret_kinds(w).is_empty() {
                true => w,
                false => removed,
            })
            .collect();
        let words = words.join(" ");
        match secret_kinds(&words).is_empty() {
            true => words,
            false => removed.to_string(),
        }
    };
    let mut inside = false;
    let mut out = Vec::new();
    for l in text.split('\n') {
        let was = inside;
        if l.contains("-----BEGIN ") {
            inside = true;
        }
        if inside && l.contains("-----END ") {
            inside = false;
        }
        if !was {
            out.push(line(l));
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::scrub;

    #[test]
    fn a_key_block_goes_whole_and_the_text_around_it_stays() {
        let head = concat!("-----BEG", "IN PRIVATE KEY-----");
        let tail = concat!("-----E", "ND PRIVATE KEY-----");
        let said = format!(
            "before\n{head}\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\nBKcwggSjAgEAAoIBAQC7\n{tail}\nafter"
        );
        assert_eq!(scrub(&said), "before\n[secret removed]\nafter");
        let open = format!("before\n{head}\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC");
        assert_eq!(scrub(&open), "before\n[secret removed]");
        let one = format!("{head} MIIEvQIB {tail}\nafter");
        assert_eq!(scrub(&one), "[secret removed]\nafter");
        assert_eq!(scrub("plain\ntext"), "plain\ntext");
    }
}
