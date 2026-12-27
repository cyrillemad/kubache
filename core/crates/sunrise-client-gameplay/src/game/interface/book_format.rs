//! Change only visible letters in the selected range. The wire format is
//! legacy Minecraft text, so colour changes also have to restore decorations.
#[derive(Clone, Copy, Default, PartialEq)]
struct Style {
    colour: Option<char>,
    decorations: u8,
}

impl Style {
    fn read(&mut self, code: char) {
        match code {
            'r' => *self = Self::default(),
            'k'..='o' => self.decorations |= bit(code),
            '0'..='9' | 'a'..='f' => {
                *self = Self {
                    colour: Some(code),
                    decorations: 0,
                }
            }
            _ => {}
        }
    }
    fn write(&mut self, next: Self, out: &mut Vec<char>) {
        if self.colour != next.colour || self.decorations & !next.decorations != 0 {
            out.extend(['§', next.colour.unwrap_or('r')]);
            self.decorations = 0;
        }
        for code in 'k'..='o' {
            if next.decorations & !self.decorations & bit(code) != 0 {
                out.extend(['§', code]);
            }
        }
        *self = next;
    }
}

fn bit(code: char) -> u8 {
    1 << (code as u8 - b'k')
}

pub(super) fn apply(text: &str, start: usize, end: usize, code: char) -> (String, usize, usize) {
    let mut input = text.chars().enumerate();
    let mut style = Style::default();
    let mut letters = Vec::new();
    while let Some((i, ch)) = input.next() {
        if ch == '§'
            && let Some((_, c)) = input.next()
        {
            style.read(c.to_ascii_lowercase());
        } else {
            letters.push((ch, style, (start..end).contains(&i)));
        }
    }
    let decoration = matches!(code, 'k'..='o');
    let remove = decoration
        && letters
            .iter()
            .filter(|l| l.2)
            .all(|l| l.1.decorations & bit(code) != 0);
    let mut out = Vec::new();
    let mut written = Style::default();
    let mut a = None;
    let mut b = 0;
    for (ch, mut s, selected) in letters {
        if selected {
            match code {
                'r' => s = Style::default(),
                _ if remove => s.decorations &= !bit(code),
                _ if decoration => s.decorations |= bit(code),
                _ => s.colour = Some(code),
            }
        }
        written.write(s, &mut out);
        if selected {
            a.get_or_insert(out.len());
            b = out.len() + 1;
        }
        out.push(ch);
    }
    let Some(a) = a else {
        let mut out: Vec<_> = text.chars().collect();
        out.splice(start..end, ['§', code]);
        return (out.into_iter().collect(), start + 2, start + 2);
    };
    written.write(style, &mut out);
    (out.into_iter().collect(), a, b)
}

#[cfg(test)]
mod tests {
    use super::apply;
    #[test]
    fn printing_toolbar_combines_and_removes_styles_without_leaking() {
        let (s, a, b) = apply("А мир! Б", 2, 5, 'l');
        assert_eq!(s, "А §lмир§r! Б");
        let (s, a, b) = apply(&s, a, b, '4');
        assert_eq!(s, "А §4§lмир§r! Б");
        let (s, a, b) = apply(&s, a, b, 'o');
        assert_eq!(s, "А §4§l§oмир§r! Б");
        let (s, a, b) = apply(&s, a, b, 'l');
        assert_eq!(s, "А §4§oмир§r! Б");
        assert_eq!(apply(&s, a, b, 'r').0, "А мир! Б");
        assert_eq!(apply("§lABC", 3, 4, 'r').0, "§lA§rB§lC");
    }
}
