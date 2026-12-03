# RAW develop

Open a camera file and the **Develop** window shows a live preview with sliders for each stage of the pipeline: white balance, demosaicing, exposure, highlight handling, tone and the working colour space. Before/After compares with the unprocessed look.

## What is supported

- **DNG** files with sensor data (2x2 RGB colour filter or linear RGB) are developed fully, including 10, 12, 14 and 16 bit data and lossless JPEG compression.
- Other camera formats (CR2, NEF, ARW, ORF, RW2 and similar) open their **embedded preview** and say so. Their sensor data is not decoded yet.
- Not supported: X-Trans sensors, lossy DNG, float DNG.

## Developing

"Develop" runs the full pipeline on a worker thread and creates a new 16-bit or 32-bit document with one layer, "Developed". The file and settings are remembered in the document, so Document > Re-develop RAW adds another version on top with changed settings.

The pipeline is new code written from public specifications and has so far been tested with synthetic files, so please report anything that looks wrong with a real file. See [files and formats](topic:files-and-formats).
