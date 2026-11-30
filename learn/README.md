# Learn market making with a recording
[简体中文](zh/README.md)

When a maker buys at its bid, it pays cash and takes on a position.
It will learn what that position earned only as prices move and it trades
again. These lessons follow that sequence from a two-fill example to the
order reports produced by Aqueduct. They are for readers who can follow
code and are new to market making.

## Reading order

1. [What a maker does](01-what-a-maker-does.md) follows the two sides of a quote.
2. [One round trip](02-one-round-trip.md) keeps the cash, position and fees for two possible exits.
3. [Adverse selection](03-adverse-selection.md) compares all the bids a maker posted with the ones that filled.
4. [Prices and sizes](04-prices-and-sizes.md) follows a bid that misses the price grid.
5. [Queue position and fills](05-queue-and-fills.md) works out how much of a trade reaches a waiting order.
6. [The time on an event](06-time.md) follows a quote, a decision and two reports on one timeline.
7. [First run on the recording](07-first-run.md) replays the bundled example and traces one order to its last report.
8. [How a backtest misleads](08-how-a-backtest-misleads.md) pairs each assumption with evidence that could test it.
9. [From backtest to paper](09-from-backtest-to-paper.md) follows a decision made while market data is arriving.

The [glossary](glossary.md) links each term to the lesson that introduces it.
The questions at the end of each lesson have answers just below them.

## Running the examples

The worked examples use invented prices, times and quantities. Lesson 7
uses the quickstart's 60-second recording of one market. The first and last
inputs in the replay are 57.564 seconds apart. The run shows how to check
a session. This short sample cannot establish how a strategy performs.
[Quickstart](../README.md#try-it) · [Run summary](07-first-run.md#read-the-summary)

On Linux, start in the repository root with the pinned Rust toolchain and
cached Cargo dependencies, `zstd`, GNU Coreutils and Python 3. Follow the
shell blocks in lesson 7 in order, starting with the release build. Run
them from the same directory so the recording, summary and session paths
agree. Only the session needs a fresh output name on a repeat run.
[First-run commands](07-first-run.md#run-and-check-the-session) ·
[Session tools](../docs/usage.md#run-a-recording-backtest)
