# Live notes: the network part, tried on its own

A small Rust program that streams 16 kHz sound to a live speech service and reads the words back, with the sockets
Windows (WinHTTP) and macOS (URLSession) already have: no new crate. It is a trial on its own branch, not part of Oyenza
Studio. The run in `.github/workflows/proof.yml` uses `tests/standin.py`, a made-up service, on Windows and macOS.
