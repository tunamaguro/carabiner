use proc_macro::TokenStream;

#[proc_macro]
pub fn embed_migrations(input: TokenStream) -> proc_macro::TokenStream {
    let _dir = syn::parse_macro_input!(input as syn::LitStr);
    quote::quote! {}.into()
}
