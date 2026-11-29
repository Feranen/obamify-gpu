# Obamify, but work on GPU when it can.
(Also you can choose custom image ration)

(And I made Claude do all work for this fork, because I can)
 
# obamify
revolutionary new technology that turns any image into obama

![example](example.gif)

# How to use

**After saving a GIF, I recommend compressing it, because the saved GIF could be several hundred megabytes.**

**Use the ui at the top of the window to control the animation, choose between saved transformations, and generate new ones.** You can change the source image and target image, and choose how they are cropped to a square (tip: if both the images are faces, try making the eyes overlap). You can also change these advanced settings:
| Setting               | Description                                                                                     |
|-----------------------|-------------------------------------------------------------------------------------------------|
| resolution            | How many cells the images will be divided into. Higher resolution will capture more high frequency details. |
| morph lenght          | Target morph length. In the app, it could take more time. The exported video/GIF will have a morph time as specified. |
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

# How it works

magic
