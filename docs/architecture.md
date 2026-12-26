# Architecture Overview — stb_image_write_nrp

> Keep this document concise and high-signal so any engineer or coding agent can understand the system in one read. Update it when boundaries or data flows change.

## System Summary

Zero-default-dependency `#![no_std]` + `alloc` image encoder library providing validated `Image`, `Image16`, and `HdrImage` views and per-format writers (`png.rs`, `bmp.rs`, `tga.rs`, `hdr.rs`, `jpeg.rs`, `zlib.rs`) with `Vec`, buffer-reuse `_into`, and `std::io::Write` surfaces.

## Components & Boundaries

| Component | Location | Responsibility |
| :--- | :--- | :--- |
| _TBD_ | _TBD_ | _Populate as core modules are created._ |

## Key Invariants & Contracts

Zero default dependencies, `#![forbid(unsafe_code)]`, `#![no_std]` + `alloc` support, upfront dimension/stride/buffer overflow validation, and byte-for-byte parity with `stb_image_write.h` v1.18.

## External Integrations & Data Stores

- _List external APIs, databases, queues, or third-party services as they are added._

## Decision History

Significant architectural choices are recorded in [`docs/decisions/`](./decisions/0000-template.md).
