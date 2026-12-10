//! The count-and-byte budget rule a bounded reply is cut by: [`within_budget`], and the
//! [`Budget`] admission rule it walks by.

#[cfg(test)]
mod tests {
    use super::within_budget;
    use std::cell::Cell;

    /// One row: the entry sizes, the count cap, the byte cap, the indices kept and how many
    /// entries the walk produced.
    struct Row {
        name: &'static str,
        sizes: &'static [usize],
        verbatim_n: usize,
        budget_bytes: usize,
        kept: &'static [usize],
        produced: usize,
    }

    #[test]
    fn within_budget_keeps_the_leading_entries_its_budget_admits() {
        let rows = [
            Row {
                name: "the count cap ends the walk",
                sizes: &[1, 1, 1],
                verbatim_n: 2,
                budget_bytes: 10,
                kept: &[0, 1],
                produced: 3,
            },
            Row {
                name: "the byte cap ends the walk",
                sizes: &[4, 4, 4],
                verbatim_n: usize::MAX,
                budget_bytes: 10,
                kept: &[0, 1],
                produced: 3,
            },
            Row {
                name: "an entry that fills the byte cap to its last byte is admitted",
                sizes: &[5, 5],
                verbatim_n: usize::MAX,
                budget_bytes: 10,
                kept: &[0, 1],
                produced: 2,
            },
            Row {
                name: "the first refusal ends the walk while a later entry would fit",
                sizes: &[4, 9, 1],
                verbatim_n: usize::MAX,
                budget_bytes: 10,
                kept: &[0],
                produced: 2,
            },
        ];
        for row in rows {
            let produced = Cell::new(0);
            let entries = row.sizes.iter().enumerate().map(|(i, &size)| {
                produced.set(produced.get() + 1);
                (i, size)
            });
            let kept: Vec<usize> =
                within_budget(entries, row.verbatim_n, row.budget_bytes, |&(_, size)| size)
                    .into_iter()
                    .map(|(i, _)| i)
                    .collect();
            assert_eq!(kept, row.kept, "{}: the kept indices", row.name);
            assert_eq!(
                produced.get(),
                row.produced,
                "{}: the entries produced are the kept ones and the refused one that ended the walk",
                row.name
            );
        }
    }
}
