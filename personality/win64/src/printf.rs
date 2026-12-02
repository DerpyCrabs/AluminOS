use alloc::{
    format,
    string::{String, ToString},
};
use core::{iter::Peekable, str::Chars};

fn field(chars: &mut Peekable<Chars<'_>>, slot: &mut impl FnMut() -> u64) -> i32 {
    if chars.next_if_eq(&'*').is_some() {
        return slot() as i32;
    }
    let mut value = 0i32;
    while let Some(c) = chars.next_if(char::is_ascii_digit) {
        value = value
            .saturating_mul(10)
            .saturating_add(c as i32 - '0' as i32);
    }
    value
}

fn float(value: f64, conversion: char, precision: usize, alternate: bool) -> String {
    let kind = conversion.to_ascii_lowercase();
    let mut result = if value.is_nan() {
        "nan".into()
    } else if value.is_infinite() {
        "inf".into()
    } else {
        let scientific = |digits| format!("{value:.digits$e}");
        let mut s = match kind {
            'f' => format!("{value:.precision$}"),
            'e' => scientific(precision),
            _ => {
                let digits = precision.max(1);
                let rounded = scientific(digits - 1);
                let exponent = rounded.split_once('e').unwrap().1.parse::<i32>().unwrap();
                if exponent < -4 || exponent >= digits as i32 {
                    rounded
                } else {
                    let decimals = (digits as i32 - exponent - 1) as usize;
                    format!("{value:.decimals$}")
                }
            }
        };
        let exponent = s.find('e').map(|at| s.split_off(at));
        if kind == 'g' && !alternate && s.contains('.') {
            while s.ends_with('0') {
                s.pop();
            }
            if s.ends_with('.') {
                s.pop();
            }
        }
        if alternate && !s.contains('.') {
            s.push('.');
        }
        if let Some(e) = exponent {
            let n = e[1..].parse::<i32>().unwrap();
            s.push_str(&format!("e{n:+03}"));
        }
        s
    };
    if conversion.is_ascii_uppercase() {
        result.make_ascii_uppercase();
    }
    result
}

pub fn format_win64_printf(
    fmt: &str,
    args: &[u64],
    read_cstr: &mut dyn FnMut(u64, usize) -> String,
    read_wstr: &mut dyn FnMut(u64, usize) -> String,
) -> String {
    let mut slots = args.iter().copied();
    let mut slot = || slots.next().unwrap_or(0);
    let mut chars = fmt.chars().peekable();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        if chars.next_if_eq(&'%').is_some() {
            out.push('%');
            continue;
        }
        let (mut left, mut plus, mut space, mut alternate, mut zero) =
            (false, false, false, false, false);
        while let Some(flag) = chars.next_if(|c| "-+ #0".contains(*c)) {
            match flag {
                '-' => left = true,
                '+' => plus = true,
                ' ' => space = true,
                '#' => alternate = true,
                _ => zero = true,
            }
        }
        let width = field(&mut chars, &mut slot);
        left |= width < 0;
        // Bound allocation driven by guest field widths and precisions.
        let limit = 1 << 20;
        let width = (width.unsigned_abs() as usize).min(limit);
        let precision = chars
            .next_if_eq(&'.')
            .map(|_| field(&mut chars, &mut slot))
            .filter(|n| *n >= 0)
            .map(|n| (n as usize).min(limit));
        let length = match chars.peek() {
            Some('h') => {
                chars.next();
                if chars.next_if_eq(&'h').is_some() {
                    "hh"
                } else {
                    "h"
                }
            }
            Some('l') => {
                chars.next();
                if chars.next_if_eq(&'l').is_some() {
                    "ll"
                } else {
                    "l"
                }
            }
            Some('z') => {
                chars.next();
                "z"
            }
            Some('I') => {
                chars.next();
                if chars.next_if_eq(&'6').is_some() && chars.next_if_eq(&'4').is_some() {
                    "I64"
                } else {
                    "I"
                }
            }
            _ => "",
        };
        let Some(conv) = chars.next() else {
            out.push('%');
            break;
        };
        let raw = slot();
        let mut prefix = "";
        let body = match conv {
            'd' | 'i' | 'u' | 'x' | 'X' | 'o' | 'p' => {
                let signed = matches!(conv, 'd' | 'i');
                let bits = if conv == 'p' {
                    64
                } else {
                    match length {
                        "hh" => 8,
                        "h" => 16,
                        "I64" | "ll" | "z" => 64,
                        _ => 32,
                    }
                };
                let masked = raw & (u64::MAX >> (64 - bits));
                let number = if signed {
                    let n = ((masked << (64 - bits)) as i64) >> (64 - bits);
                    prefix = sign(n < 0, plus, space);
                    n.unsigned_abs()
                } else {
                    masked
                };
                let mut digits = match conv {
                    'x' => format!("{number:x}"),
                    'X' => format!("{number:X}"),
                    'p' => format!("{number:016X}"),
                    'o' => format!("{number:o}"),
                    _ => number.to_string(),
                };
                if precision == Some(0) && number == 0 && conv != 'p' {
                    digits.clear();
                }
                if alternate && number != 0 {
                    if conv == 'x' {
                        prefix = "0x";
                    } else if conv == 'X' {
                        prefix = "0X";
                    }
                }
                let mut zeros = precision.unwrap_or(0).saturating_sub(digits.len());
                if alternate && conv == 'o' && !digits.starts_with('0') {
                    zeros = zeros.max(1);
                }
                zero &= precision.is_none();
                "0".repeat(zeros) + &digits
            }
            's' | 'S' => {
                zero = false;
                let max = precision.unwrap_or(limit);
                let mut s = if max == 0 {
                    String::new()
                } else if conv == 'S' || length == "l" {
                    read_wstr(raw, max)
                } else {
                    read_cstr(raw, max)
                };
                let mut end = max.min(s.len());
                while !s.is_char_boundary(end) {
                    end -= 1;
                }
                s.truncate(end);
                s
            }
            'c' => {
                zero = false;
                char::from(raw as u8).to_string()
            }
            'f' | 'F' | 'e' | 'E' | 'g' | 'G' => {
                let n = f64::from_bits(raw);
                prefix = sign(n.is_sign_negative(), plus, space);
                zero &= n.is_finite();
                float(n.abs(), conv, precision.unwrap_or(6), alternate)
            }
            _ => {
                out.push('%');
                out.push(conv);
                continue;
            }
        };
        let pad = width.saturating_sub(body.len() + prefix.len());
        if !left && !zero {
            out.extend(core::iter::repeat_n(' ', pad));
        }
        out.push_str(prefix);
        if !left && zero {
            out.extend(core::iter::repeat_n('0', pad));
        }
        out.push_str(&body);
        if left {
            out.extend(core::iter::repeat_n(' ', pad));
        }
    }
    out
}
fn sign(negative: bool, plus: bool, space: bool) -> &'static str {
    if negative {
        "-"
    } else if plus {
        "+"
    } else if space {
        " "
    } else {
        ""
    }
}
