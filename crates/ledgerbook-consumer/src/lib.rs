//! A stand-in for a product that depends on ledgerbook, such as `weighhouse`, or a program that uses it through a port.
//! It has no code: its tests are the code. They use the library crates only, and never the CLI, so a
//! rule that only the CLI knows would show here as a test that cannot be written.
