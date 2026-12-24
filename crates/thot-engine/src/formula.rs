//! Safe arithmetic expressions used by formula marks.
use std::collections::BTreeMap;

pub(crate) fn evaluate(expression: &str, values: &BTreeMap<String, f64>) -> Result<f64, String> {
    let mut parser = Parser {
        input: expression.as_bytes(),
        offset: 0,
        values,
    };
    let result = parser.expression()?;
    parser.whitespace();
    if parser.offset != parser.input.len() {
        return Err("unexpected token in formula".into());
    }
    if result.is_finite() {
        Ok(result)
    } else {
        Err("formula result is not finite".into())
    }
}

struct Parser<'a> {
    input: &'a [u8],
    offset: usize,
    values: &'a BTreeMap<String, f64>,
}

impl Parser<'_> {
    fn whitespace(&mut self) {
        while self
            .input
            .get(self.offset)
            .is_some_and(u8::is_ascii_whitespace)
        {
            self.offset += 1;
        }
    }
    fn eat(&mut self, byte: u8) -> bool {
        self.whitespace();
        if self.input.get(self.offset) == Some(&byte) {
            self.offset += 1;
            true
        } else {
            false
        }
    }
    fn expression(&mut self) -> Result<f64, String> {
        let mut value = self.term()?;
        loop {
            if self.eat(b'+') {
                value += self.term()?;
            } else if self.eat(b'-') {
                value -= self.term()?;
            } else {
                return Ok(value);
            }
        }
    }
    fn term(&mut self) -> Result<f64, String> {
        let mut value = self.unary()?;
        loop {
            if self.eat(b'*') {
                value *= self.unary()?;
            } else if self.eat(b'/') {
                value /= self.unary()?;
            } else {
                return Ok(value);
            }
        }
    }
    fn unary(&mut self) -> Result<f64, String> {
        if self.eat(b'-') {
            return Ok(-self.unary()?);
        }
        if self.eat(b'+') {
            return self.unary();
        }
        self.primary()
    }
    fn primary(&mut self) -> Result<f64, String> {
        self.whitespace();
        if self.eat(b'(') {
            let value = self.expression()?;
            if !self.eat(b')') {
                return Err("missing closing parenthesis".into());
            }
            return Ok(value);
        }
        if self.input.get(self.offset).is_some_and(u8::is_ascii_digit)
            || self.input.get(self.offset) == Some(&b'.')
        {
            let start = self.offset;
            while self.input.get(self.offset).is_some_and(|byte| {
                byte.is_ascii_digit()
                    || *byte == b'.'
                    || *byte == b'e'
                    || *byte == b'E'
                    || *byte == b'+'
                        && matches!(
                            self.input.get(self.offset.wrapping_sub(1)),
                            Some(b'e' | b'E')
                        )
                    || *byte == b'-'
                        && matches!(
                            self.input.get(self.offset.wrapping_sub(1)),
                            Some(b'e' | b'E')
                        )
            }) {
                self.offset += 1;
            }
            return std::str::from_utf8(&self.input[start..self.offset])
                .ok()
                .and_then(|text| text.parse().ok())
                .ok_or_else(|| "invalid number in formula".into());
        }
        let name = self.identifier()?;
        if !self.eat(b'(') {
            return self
                .values
                .get(&name)
                .copied()
                .ok_or_else(|| format!("unknown formula value {name:?}"));
        }
        let mut args = Vec::new();
        if !self.eat(b')') {
            loop {
                args.push(self.expression()?);
                if self.eat(b')') {
                    break;
                }
                if !self.eat(b',') {
                    return Err("expected comma in formula function".into());
                }
            }
        }
        match (name.as_str(), args.as_slice()) {
            ("abs", [value]) => Ok(value.abs()),
            ("min", [first, second, rest @ ..]) => {
                Ok(rest.iter().fold(first.min(*second), |v, x| v.min(*x)))
            }
            ("max", [first, second, rest @ ..]) => {
                Ok(rest.iter().fold(first.max(*second), |v, x| v.max(*x)))
            }
            _ => Err(format!("unsupported formula function or arguments: {name}")),
        }
    }
    fn identifier(&mut self) -> Result<String, String> {
        self.whitespace();
        let start = self.offset;
        while self
            .input
            .get(self.offset)
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            self.offset += 1;
        }
        if start == self.offset {
            return Err("expected a number, value, or parenthesized expression".into());
        }
        Ok(std::str::from_utf8(&self.input[start..self.offset])
            .unwrap()
            .to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_arithmetic_and_clamped_relative_error() {
        let values = BTreeMap::from([("actual".into(), 110.0), ("required".into(), 100.0)]);
        assert_eq!(
            evaluate("max(0, 1 - abs(actual - required) / required)", &values),
            Ok(0.9)
        );
    }

    #[test]
    fn rejects_unknown_names_division_by_zero_and_code() {
        let values = BTreeMap::new();
        assert!(evaluate("unknown", &values).is_err());
        assert!(evaluate("1 / 0", &values).is_err());
        assert!(evaluate("std::process::exit(0)", &values).is_err());
    }
}
