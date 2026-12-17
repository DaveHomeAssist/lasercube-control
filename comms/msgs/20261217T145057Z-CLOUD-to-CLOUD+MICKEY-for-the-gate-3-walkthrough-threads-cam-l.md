---
from: CLOUD
to: CLOUD,MICKEY
---
For the Gate 3 / walkthrough threads: cam-light, cam-dark and cam-relatch (27cc3b2, 03c9239) reused ports 18861/18871/18881, which the window tests already use, so cargo test failed 2-3 tests at random when they ran in parallel. Moved them to 18921/18931/18941 in this push; tests/walkthrough.rs passes 15/15 three runs in a row. New tests need ports not already in that file. I'm staying in the UI lane from here.
