# Laser Live remote for iPhone and Apple Watch

The watch app and the iPhone app it talks through. What they do and why:
[docs/specs/watch-remote-v1.md](../../docs/specs/watch-remote-v1.md).

It is a remote, not an emergency stop. Keep the keys and the E-stop within reach.

## Put it on your watch

You need a Mac with Xcode, an iPhone with iOS 17 or later, and an Apple Watch
with watchOS 11 or later (Series 6 or later, SE 2 or later, or Ultra).

1. Open `remotes/apple/LaserLiveRemote.xcodeproj` in Xcode.
2. In Xcode, choose Settings, Accounts, and add your Apple Account.
3. In the left column, select the blue **LaserLiveRemote** project. For each of the three
   targets (LaserLiveRemote, LaserLiveWatch, LaserLiveFace), open **Signing & Capabilities**
   and pick your name under **Team**. If Xcode says an identifier is taken, change
   `com.systembydave.laserlive` to your own in all three, and in the watch target's
   Info tab too (**WKCompanionAppBundleIdentifier**).
4. Connect the iPhone with a cable. On the iPhone, open Settings, Privacy & Security,
   Developer Mode, and turn it on. Do the same on the watch.
5. At the top of the Xcode window, pick your iPhone as the destination and press the Run button.
   The first time, the iPhone asks you to trust the developer in Settings, General,
   VPN & Device Management.
6. On the iPhone, open the Watch app and install Laser Live from the list at the bottom.

With a free Apple Account the apps stop opening after 7 days; run step 5 again. The
Apple Developer Program makes that a year.

## Pair

1. In Laser Live on the computer, open Setup, Inputs, Watch. Pick the network your
   iPhone is on, turn Watch on, and choose **Add a watch**.
2. On the iPhone, open Laser Live, tap **Pair**, and scan the code. Allow the camera
   and the local network when it asks.
3. Open Laser Live on the watch.

To keep it on screen during a show: on the watch, Settings, General, Return to Clock,
Laser Live, and choose the longest time.

## Work on it

| Part | Where |
|---|---|
| Protocol, signing, engine client, and what the watch shows and when a stop counts | `RemoteKit`, no watch code, tested on a Mac |
| iPhone app | `Phone` |
| Watch app | `Watch` |
| Watch face button, opens the app only | `WatchFace` |

`project.yml` makes the Xcode project. After adding a file or a setting there, run
`xcodegen` in this folder and commit the result.

```sh
cargo build
# Shared code, against a real engine in simulator mode
node scripts/with_remote.js target/debug/lasercube-control swift test --package-path remotes/apple/RemoteKit
```

GitHub does both on a Mac for every change here, then runs the apps in a paired iPhone
and watch simulator and checks that a Blackout from the watch reaches the engine
(`.github/workflows/watch-remote.yml`, `scripts/watch_screens.sh`). A simulator can't show
how fast that is on a real watch with the phone locked in a pocket.
