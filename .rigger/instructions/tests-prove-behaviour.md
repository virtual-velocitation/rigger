# Tests prove behaviour

A test proves what code does. No test asserts what a config file, a document, a spec, a skill or
an agent definition of this repository says, or the wording of text held in code: such a change
is made, and the reviewer reads it. Where a criterion changes only config or wording, write no
test for it and say so in the hand-back. A test that runs a script or the product with such a
file as its input proves behaviour and stays.

A test that must tell one message of the product from another compares against the product's own
constant, function or error kind, never against a copy of the sentence. A piece that rewords a
message a test pins changes that test to compare so, and does not copy the new sentence into it.
