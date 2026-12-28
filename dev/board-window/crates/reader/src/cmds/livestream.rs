pub fn parse_step(line: &str) -> Option<(&str, &str, &str)> {
    let at = line.get(..5).filter(|t| {
        t.bytes().enumerate().all(|(i, c)| {
            if i == 2 {
                c == b':'
            } else {
                c.is_ascii_digit()
            }
        })
    })?;
    let (kind, said) = line[5..]
        .strip_prefix(' ')?
        .split_once(' ')
        .unwrap_or((&line[6..], ""));
    Some((at, kind, said.trim()))
}
