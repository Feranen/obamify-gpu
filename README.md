# Obamify, but work on GPU when it can.
(Also you can choose custom image ration)

(And I made Claude do all work for this fork, because I can)
 
# obamify
revolutionary new technology that turns any image into obama

![example](example.gif)

# How to use

**Use the ui at the top of the window to control the animation, choose between saved transformations, and generate new ones.** You can change the source image and target image, and choose how they are cropped to a square (tip: if both the images are faces, try making the eyes overlap). You can also change these advanced settings:
| Setting               | Description                                                                                     |
|-----------------------|-------------------------------------------------------------------------------------------------|
| resolution            | How many cells the images will be divided into. Higher resolution will capture more high frequency details. |
| morph length          | Exact duration of the whole morph, in the app and in exported video/GIF. The morph is simulated once ("baked"), so changing this or pressing play again never re-simulates. |
| morph options         | Opens the *morph options* window: **easing** of the morph (linear, smoothstep, sine/quad/cubic/quart/quint/expo/circ/bounce, each in / out / in-out), **delay before** (the first frame is held this long before the morph starts) and **delay after** (the last frame is held this long after it ends). The curve preview shows the whole timeline. Delays are added on top of *morph length*, and exports include them. Settings are remembered between runs. |
| proximity importance  | How much the algorithm changes the original image to make it look like the target image. Increase this if you want a more subtle transformation. |
| algorithm             | The algorithm used to calculate the assignment of each pixel. Optimal will find the mathematically optimal solution, but is extremely slow for high resolutions. |


### Building from source

1. Install [Rust](https://www.rust-lang.org/tools/install)
2. Unpack ffmpeg to /FFmpeg/
3. Run `cargo run --release` in the project folder

~~#### Running the web version locally~~
~~1. Install [Rust](https://www.rust-lang.org/tools/install)~~
~~2. Install the required target with `rustup target add wasm32-unknown-unknown`~~
~~3. Install Trunk with `cargo install --locked trunk`~~
~~4. Run `trunk serve --release --open`~~

This version doesn't support web build. But I haven't really touched web stuff.

# Baked animation

The whole morph is simulated once and stored (positions as 16-bit values, with keyframes spaced just wide enough to stay within a memory budget and a Catmull-Rom curve between them). After that:

- playing is only reading the recording, so it is smooth and has no simulation cost;
- the morph lasts exactly *morph length* seconds, whatever the frame rate;
- "play transformation" and the morph length slider replay instantly;
- each direction (normal / reverse) is baked once and kept until the assignments change;
- exports read the same bake, so a saved video/GIF matches the preview exactly.

While a morph is baking, its first frame stays on screen and a progress bar is shown.

# How it works

magic
