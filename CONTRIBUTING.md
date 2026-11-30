# Contributing to Aqueduct

Changes to the recorder, loader, replay, simulator and paper sessions are
welcome, as are tests, documentation fixes and corrections to the venue
register. Strategies, research results and live order submission are outside
the project's current scope. A maintainer must review any code that can sign
or send an order before anyone runs it anywhere.

Contributions from coding agents are welcome under the same
[working rules](AGENTS.md). For the build instructions and the three checks
to run from the repository root, see [Build and test](docs/usage.md#build-and-test).

## Open an issue

For anything beyond a small fix, open an issue before starting work.
Choose **New issue** in **Issues**.

- Use **Bug report** to show how to reproduce a problem.
- Use **Change proposal** to agree on the scope and how to verify the result.
- Use **Venue fact** to add or correct a sourced statement in the
  [venue register](docs/venues/README.md).

Keep market data, vendor samples and credentials out of issues and pull
requests, including attachments. Use synthetic input or refer to a fixture
already in the repository. Report security problems privately through the
[security policy](SECURITY.md).

## Send a pull request

Before changing `hl-types`, the `Strategy` or `OrderGateway` trait, or the
raw recording format, write an [RFC](docs/rfc/). Keep each task on its own
branch and submit it in one pull request. Write issues and pull requests in
English.

Link the issue the pull request closes, if there is one. Describe what
changed, list the commands you ran and their results, and state what you
did not verify. Identify any documents you updated.

Unless you explicitly state otherwise, contributions you intentionally submit
for inclusion are dual-licensed under `MIT OR Apache-2.0`, without additional
terms or conditions. See the [licence](README.md#licence).
