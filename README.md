# GlassBench recording for [x86Sim #1078](https://github.com/x86sim/x86sim/issues/1078)

[Original MP4](GlassBench.mp4) · [Decoded counter measurements](metrics.json)

A ten-second timed MCP recording of the public [GlassBench demo](https://github.com/0xdaniell/pomekit/tree/21b468ed4651a9b99369b9a3b68406a8c980d2d5/bench/GlassBench) on a simulated iPhone 17 Pro running iOS 27.2. The source was x86Sim 0.22.2 via PomeKit with a custom software H.264 wrapper at CRF 18. The MP4 is unchanged. It contains only video.

The black and white strip encodes a counter updated on each display-link tick. Run [the checker](https://github.com/0xdaniell/pomekit/blob/21b468ed4651a9b99369b9a3b68406a8c980d2d5/bench/video.py) from the PomeKit checkout with the downloaded MP4 as its argument. Keep the original timestamps. This sample reached 60.03 distinct updates/s. Longer recordings and captures during interaction ran slower on the same host, as described in the issue.

This capture predates the per-clip quality option in [#1077](https://github.com/x86sim/x86sim/pull/1077). It illustrates how to measure motion and does not establish performance for that PR.

SHA-256 of GlassBench.mp4 is `b146ea36a79a1d92c003d0706897680c48bd9250014f92f9d83bd3a56ec5ef49`.
