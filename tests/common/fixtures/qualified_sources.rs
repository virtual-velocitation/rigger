//! THE QUALIFIED SOURCES: the tree a qualified term's locate is proven over (spec 161, A
//! QUALIFIED TERM LOCATES WHAT ITS QUALIFIER KEEPS), on the show, around and lookup surfaces.
//! It names no crate, so every lane compiles it.

/// Two product types named `R` in two files, each with a `new` in an impl over a lifetime
/// parameter, and a test `R` beside them; a product `S<'s>::new` and a test `S::new`, which the
/// second step's suffix rule tells apart; and a trait `Tr` whose default method `m` a product `R`
/// and a test `U` implement, and a test `V` takes. Every file under `tests` is test code.
pub const QUALIFIED: &[(&str, &str)] = &[
    (
        "r.rs",
        "struct R<'r>(&'r str);\n\
         impl<'r> R<'r> { fn new() {} }\n\
         pub trait Tr { fn m(&self) {} }\n\
         impl Tr for R<'_> { fn m(&self) {} }\n",
    ),
    (
        "q.rs",
        "struct R<'q>(&'q str);\n\
         impl<'q> R<'q> { fn new() {} }\n",
    ),
    (
        "s.rs",
        "struct S<'s>(&'s str);\n\
         impl<'s> S<'s> { fn new() {} }\n",
    ),
    (
        "tests/t.rs",
        "use r::Tr;\n\
         struct R<'t>(&'t str);\n\
         impl<'t> R<'t> { fn new() {} }\n\
         struct S;\n\
         impl S { fn new() {} }\n\
         struct U;\n\
         impl Tr for U { fn m(&self) {} }\n\
         struct V;\n\
         impl Tr for V {}\n",
    ),
];
