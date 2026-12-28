# 209: A spec that names only new files in its criteria launches

## Goal

`rigger run` refuses a correct launch when a spec's criteria name only files the work will create,
and tells the operator to change `--base`. The only way past it today is to edit the spec. Such a
spec launches.

## What exists today

- Before a run branch is made, `refuse_when_base_lacks_spec_paths` (`src/cli/mod.rs:2611`) takes the
  paths named in the spec's criteria and looks for them on the base. Where none exists it refuses,
  as a guard against a wrong base. Where some exist it warns and goes on.
- A spec whose criteria name only new files is refused on a correct base. Met on spec 205 on
  2026-12-26, whose criteria named one new file while its other sections cited files that exist.

## Constraints

- A launch on a base that holds none of the files a spec names anywhere is still refused.
- No command, flag or config key is added.
- The mechanism is the builder's.

## Done when

- [ ] The guard looks for the files a spec names anywhere in its text, not only in its criteria.
  - A spec whose criteria name only files that do not exist on the base, and which names a file
    that does exist there in another section, launches with the warning a partial match prints
    today.
  - A spec none of whose named files exist on the base is refused as today, and the refusal also
    says that a spec naming only files it creates is let through by naming one file that exists.

## Out

- Any other check a launch makes.
