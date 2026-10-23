use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};
use sha2::{Digest, Sha256};

// Rust tokenization removes ordinary comments and whitespace. Doc attributes
// also have no effect on persisted data or evaluation and are removed here.
fn semantic_tokens(tokens: TokenStream) -> TokenStream {
    let mut input = tokens.into_iter().peekable();
    let mut output = TokenStream::new();
    while let Some(token) = input.next() {
        if matches!(&token, TokenTree::Punct(p) if p.as_char() == '#') {
            let inner = if matches!(input.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '!') {
                input.next()
            } else {
                None
            };
            if let Some(TokenTree::Group(group)) = input.peek() {
                if group.delimiter() == Delimiter::Bracket
                    && matches!(group.stream().into_iter().next(), Some(TokenTree::Ident(name)) if name == "doc")
                {
                    input.next();
                    continue;
                }
            }
            output.extend([token]);
            output.extend(inner);
            continue;
        }
        output.extend([match token {
            TokenTree::Group(group) => TokenTree::Group(Group::new(
                group.delimiter(),
                semantic_tokens(group.stream()),
            )),
            other => other,
        }]);
    }
    output
}

pub fn fingerprint<'a>(sources: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut hash = Sha256::new();
    hash.update(b"typeql-semantic-tokens-v1\0");
    for (path, source) in sources {
        hash.update(path.as_bytes());
        hash.update([0]);
        if path.ends_with(".rs") {
            let tokens = source
                .parse::<TokenStream>()
                .unwrap_or_else(|e| panic!("{path}: {e}"));
            hash.update(semantic_tokens(tokens).to_string().as_bytes());
        } else {
            hash.update(source.as_bytes());
        }
        hash.update([0]);
    }
    format!("{:x}", hash.finalize())
}
