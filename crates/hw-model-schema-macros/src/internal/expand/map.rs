use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::ext::IdentExt;
use syn::parse2;

use crate::internal::syntax::{OrderedMapDecl, OrderedPlacementDecl};

mod hier;
mod instance;
mod ordered;

pub(in crate::internal) fn run(input: TokenStream) -> TokenStream {
    parse2::<OrderedMapDecl>(input)
        .and_then(|decl| {
            let body = ordered::expand(&decl)?;
            let facade = crate::internal::crate_path::facade()?;
            let ast = super::ast::register_map(&decl, &facade);
            Ok(quote!(#body #ast))
        })
        .unwrap_or_else(syn::Error::into_compile_error)
}

fn layout_path(definition: &syn::Path) -> syn::Path {
    let mut layout = definition.clone();
    if let Some(last) = layout.segments.last_mut() {
        last.ident = format_ident!("{}Layout", last.ident);
    }
    layout
}

fn placement_constant(symbol: &syn::Ident) -> syn::Ident {
    format_ident!("{}", symbol.unraw().to_string().to_uppercase())
}

// Both fixed maps and the static part of a bound map expose the same
// declaration metadata, including the distinction between one leaf and [1].
fn placement_spec(
    placement: &OrderedPlacementDecl,
    id: &syn::Ident,
    facade: &TokenStream,
    offset: &TokenStream,
    stride: &TokenStream,
) -> TokenStream {
    let variant = super::register::variant(&placement.symbol);
    let name = placement.symbol.to_string();
    let definition = &placement.definition;
    let count = placement.count.0;
    let documentation = placement.documentation.metadata(facade);
    let bank = placement.bank.then(|| quote!(.as_bank()));
    quote! {
        #facade::RegisterMapPlacement::new(
            #id::#variant, #name, #offset, #count, #stride,
            #facade::RegisterLayoutGeometry::new(
                <#definition as #facade::RegisterLayout>::ALIGNMENT,
                <#definition as #facade::RegisterLayout>::EXTENT,
            ),
        ).with_documentation(
            (#documentation).with_fallback(<#definition as #facade::RegisterLayout>::DOCUMENTATION),
        ) #bank
    }
}
