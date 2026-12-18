use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy)]
pub(crate) enum Part<'a> {
    Literal(&'a str),
    Placeholder(&'a str),
}

pub(crate) fn visit<'a>(
    template: &'a str,
    mut visit: impl FnMut(Part<'a>) -> Result<()>,
) -> Result<()> {
    let mut rest = template;
    while let Some((literal, token)) = rest.split_once('{') {
        ensure!(!literal.contains('}'), "unexpected closing brace in output template");
        visit(Part::Literal(literal))?;
        let (token, next) = token.split_once('}').context("unclosed output placeholder")?;
        visit(Part::Placeholder(token))?;
        rest = next;
    }
    ensure!(!rest.contains('}'), "unexpected closing brace in output template");
    visit(Part::Literal(rest))
}
