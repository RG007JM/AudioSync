# AudioSync 2.0 — Rust / native egui

A complete source port of AudioSync 1.1. No Python, Tkinter, Tauri, webview, JavaScript, or Node runtime. Uses eframe/egui with the Glow/OpenGL renderer, native file dialogs and a RustFFT signal-processing engine. FFmpeg/FFprobe are still external programs used for stream metadata and decoding.

## Windows (first build)

1. Install the stable Rust toolchain from https://rustup.rs/ (default MSVC toolchain) and the Visual Studio Build Tools with **Desktop development with C++** if not already installed. Open a new command prompt after installing.
2. Install a recent FFmpeg Windows build from https://ffmpeg.org/download.html or place `ffmpeg.exe` and `ffprobe.exe` in this project's `bin` folder. If using PATH, both `ffmpeg -version` and `ffprobe -version` should work in Command Prompt.
3. Run `Build_Windows.bat`. It runs the regression suite and builds the release executable. Cargo needs internet on the first build to resolve and fetch the dependencies. It stops on error, so no successful build is reported unless both Cargo commands succeeded.
4. Open `dist/AudioSync.exe`. Once compiled, the app does not require Cargo or Rust at runtime. Keep the FFmpeg tools in `dist/bin` if they are not installed on PATH. The build script copies local tools into `dist/bin` if present.

Alternatively run `cargo test --lib`, `cargo check --all-targets`, and `cargo build --release --bin audiosync`. The GUI executable is under `target/release`. The included GitHub Actions workflow can build/test and upload a Windows executable when you put this project at the root of a GitHub repository. The workflow has not been run in this environment.

## Usage

**Dub transfer (default): all three tracks are required.**

- Reference Japanese (BD): the timing to preserve.
- Source Japanese (CR): matching language track from the source release.
- Source Dub (CR): the target language track to transfer to the BD. It can be a different file if needed.

Browse for files or choose a drop destination and drag a file into the app. Track lists show absolute FFprobe stream indices, language, codec, channel count and title. Language tags help choose a default, but verify the chosen tracks manually. Selecting the source Japanese file populates the dub slot if empty; use the explicit source-file button to replace it otherwise. For a single MKV containing all tracks, load the reference file and click **Use reference file for other tracks**. Select the distinct tracks. The source and reference are never edited.

Click **Calculate delay**. Copy the signed integer into MKVToolNix's **Delay (in ms)** property for the original dub stream. Positive means play the dub later; negative means earlier. Do not apply a second delay if one is already incorporated in the target audio timestamps. Check the actual mux playback near the beginning, middle and end. For audio extracted or remuxed with different timestamps, analyze the actual files you intend to use.

**Direct sync (2 tracks)** hides Source Japanese and compares reference/target directly. It is not the default workflow for transferring a dub.

## Engine details

The port retains 1.1's FFmpeg seek/resample command, 8 kHz stereo analysis, mid/side features, exact three-section 100–3200 Hz Butterworth filter coefficients, mean-subtracted normalized FFT cross-correlation, peak interpolation, and confidence thresholds (0.16 correlation and 1.12 peak ratio outside ±50 ms). Windows are spread across the common duration. Each comparison is accepted only with at least three reliable matches and at least half the windows matching; accepted delays must span no more than 5 ms. The median is used and the least-squares drift estimate is reported. In dub mode, the JP-to-JP median and source JP-to-dub median are added, then rounded once to whole milliseconds. Direct reference-to-dub verification is performed last. A variable direct comparison or a disagreement greater than 5 ms prevents a fixed recommendation. If direct verification is inconclusive, the program may recommend the Japanese-first estimate if both required comparisons are consistent, with an explicit playback-check warning. Sampling cannot rule out every localized edit or drift. A reported delay is not a guarantee of lip sync. FFmpeg seeking, downmixing and source timestamps can affect results.

Two analysis workers by default, configurable from 1–4, operate on separate windows within each comparison. Memory scales with workers/window length/search range, not movie duration. FFmpeg stdout and stderr are drained concurrently. Cancellation kills running decode subprocesses; an in-progress FFT finishes before returning. No automatic muxing: the original input files are read-only and the result is intended for MKVToolNix. Diagnostic reports use a new filename (existing files are never overwritten). Dark/light mode and analysis settings persist via eframe storage. Plots and tables show sampled results, not full-frame verification. Files/tracks are selected anew after restarting.

## Tanya regression benchmark

`fixtures/Tanya_python_1.1_baseline.json` is the actual report from AudioSync **1.1 Python**, copied for reference, not a result generated by this Rust build. Original results: +928.731 ms (BD JP vs CR JP), +30.616 ms (CR JP vs CR EN), +959.347 ms combined, +959 ms rounded; +959.642 ms independent verification. Rust regression tests include those historical sample rows and assert the +959 ms recommendation; a separate command reanalyzes the original media using Rust:

```powershell
cargo run --release --bin verify -- "C:\path\[Judas] Saga of Tanya the Evil Movie (12).mkv" 0 2 1
```

Stream indices are the FFprobe absolute indices, in the order reference, source Japanese, dub. Check the actual indices if the media changes. The command prints a JSON report to stdout and progress to stderr; it returns an error if no fixed delay is recommended. Comparing Rust and Python results within a small numerical tolerance (and matching the recommendation) is the intended acceptance check. The original MKV is not included in this package.

## Build and verification status

The source, launcher, tests and Windows CI workflow are supplied. **The Rust compiler, Cargo, and registry access were unavailable in the authoring environment. No Rust compilation, automated Rust test execution, GUI smoke test, Windows executable, or runtime benchmark is claimed.** The 1.1 report is an existing Python baseline only. Dependency top-level versions are pinned for the main GUI/FFT libraries, but no Cargo.lock could be generated here; the first successful Cargo build resolves it. Keep the generated lockfile for reproducible builds. The GUI is a native Rust implementation, not a visual mockup. No FFmpeg binaries are bundled. On Linux, building may additionally need system OpenGL, X11/Wayland, and portal/DBus libraries; Windows is the primary target.
