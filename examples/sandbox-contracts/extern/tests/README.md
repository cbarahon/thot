# External argument binding fixture

[`binding-fixture.sh`](binding-fixture.sh) writes each received argument followed by a NUL byte. The fixture makes spaces, empty strings, leading dashes and repeated values observable as distinct argument boundaries without interpreting them as shell syntax.

The project authoring example references this source path. For a v1 assessment, copy it below `definition/extern/`, declare its parameters and executable mode, and compare the resulting bytes as an observation. It is synthetic and has no access to the host filesystem beyond the bytes written to standard output.
