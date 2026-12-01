/// Windows release versions have three or four unsigned 16-bit components.
/// A missing fourth component sorts as zero.
pub fn components(value: &str) -> Option<[u16; 4]> {
    let mut parts = value.split('.');
    let mut numbers = [0; 4];
    for component in &mut numbers[..3] {
        *component = number(parts.next()?)?;
    }
    if let Some(correction) = parts.next() {
        numbers[3] = number(correction)?;
    }
    parts.next().is_none().then_some(numbers)
}

fn number(value: &str) -> Option<u16> {
    if value.is_empty()
        || !value.bytes().all(|byte| byte.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        return None;
    }
    value.parse().ok()
}
