# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and
this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.0.1] - 2026-12-29

### Fixed

- Letters and digits beyond ASCII no longer pass as `a` or `0` in patterns such as `^a` or
  `^[a-z]+$`.

## [1.0.0] - 2026-12-29

First release.

### Added

- `CounterCheck`, which confirms requests with the rules of an OpenAPI document or a JSON
  Schema, and `Jwt`, which confirms tokens.

[Unreleased]: https://github.com/fernandodilland/counter-check/compare/v1.0.1...HEAD
[1.0.1]: https://github.com/fernandodilland/counter-check/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/fernandodilland/counter-check/releases/tag/v1.0.0
