# Changelog

## [0.11.3](https://github.com/aenzenith/glimpsfy/compare/v0.11.2...v0.11.3) (2027-01-01)


### Bug Fixes

* **capture:** moved windows, a sleeping computer and a stopped scroll were not noticed ([049951b](https://github.com/aenzenith/glimpsfy/commit/049951be6230b5f647887bc2e6cd13c02292f538))
* **editor:** a crop lost its ratio at the image's edge, and a voice note stopped a save ([d43aa45](https://github.com/aenzenith/glimpsfy/commit/d43aa450102d5aac2e4a29153454da6a85c86553))
* **history:** captures on a disconnected drive lost their entries, and a cancelled upload went on ([033c23f](https://github.com/aenzenith/glimpsfy/commit/033c23f53055c79d324fdcaf3d35498608d9c2c7))
* **recorder:** the saved GIF width was ignored, and search missed Japanese and Chinese words ([21cf195](https://github.com/aenzenith/glimpsfy/commit/21cf1954630c5e64e9c2e0ae5a2dec6ab615c498))
* **upload:** copies made for an upload and the agents' old log entries stayed on disk ([9b1d3d5](https://github.com/aenzenith/glimpsfy/commit/9b1d3d507c4e32e436377e0085c3d93f274964cd))

## [0.11.2](https://github.com/aenzenith/glimpsfy/compare/v0.11.1...v0.11.2) (2026-12-28)


### Bug Fixes

* **editor:** keys, the crop and the order of objects did not do what they showed ([f94c359](https://github.com/aenzenith/glimpsfy/commit/f94c35928fceb9dc3454c4c78a9507caeb9a25af))
* **history:** captures were lost when the database, a save or a quit went wrong ([f69589a](https://github.com/aenzenith/glimpsfy/commit/f69589a0c8b1808f93f60b8b144b8e5d465b6988))
* **overlay:** the bars covered each other and the size label near the screen's edges ([2893f28](https://github.com/aenzenith/glimpsfy/commit/2893f28f7eefb976931d3cf00799e794890d2a1f))
* **toast:** toasts, pins and the shelf did not say where a file went or what failed ([ac04b42](https://github.com/aenzenith/glimpsfy/commit/ac04b42381c895df92fffb3d8de86b2bf56d66f6))

## [0.11.1](https://github.com/aenzenith/glimpsfy/compare/v0.11.0...v0.11.1) (2026-12-25)


### Bug Fixes

* **capture:** a scrolling capture over a video filled the memory ([4b5565e](https://github.com/aenzenith/glimpsfy/commit/4b5565eff8c1b0c71f75059f194bd1ae3c9398fb))
* **editor:** quitting threw unsaved drawings away without asking ([5886e31](https://github.com/aenzenith/glimpsfy/commit/5886e316d891abb6d108e80b87b32da41afa9e94))
* **history:** text deleted before 0.10 stayed readable in the database ([0542332](https://github.com/aenzenith/glimpsfy/commit/05423327911311851c89ff14de05b8139dc71196))
* **send:** Send to app pasted what was copied while the app opened ([355f6c9](https://github.com/aenzenith/glimpsfy/commit/355f6c95cfbbfb9b5d7cc47a138fe1090acd6bd9))
* **upload:** a second upload lost the deletion key of the first ([451f1e3](https://github.com/aenzenith/glimpsfy/commit/451f1e3ca1f5e45ea34f60b0b7e3ab6b71bc8389))

## [0.11.0](https://github.com/aenzenith/glimpsfy/compare/v0.10.0...v0.11.0) (2026-12-25)


### Features

* **history:** a search suggested reading the text shown in recordings ([53a16cf](https://github.com/aenzenith/glimpsfy/commit/53a16cf726046282f127c84e3001b77fd5d15aac))
* **pin:** live pins could be opened from the menus, the overlay and a frozen pin ([498af44](https://github.com/aenzenith/glimpsfy/commit/498af44b8c8f8d176c341fa2833ddbc57287d285))
* **shelf:** the Copied and Saved toasts named their shelf button ([a0ca12a](https://github.com/aenzenith/glimpsfy/commit/a0ca12a7428927faea94ec8688a1c935f0abd0bb))

## [0.10.0](https://github.com/aenzenith/glimpsfy/compare/v0.9.0...v0.10.0) (2026-12-25)


### Features

* **agents:** an agent could ask the user to mark a place on the screen ([0107056](https://github.com/aenzenith/glimpsfy/commit/0107056582f4eb8155742a9851d939d40e5752fb))
* **annotate:** a note could be spoken while V is held down ([79d043d](https://github.com/aenzenith/glimpsfy/commit/79d043d5ef4e02947320b4b0d0aa3cc15c2cca20))
* **capture:** an area of the screen could be watched for a change ([501c0ef](https://github.com/aenzenith/glimpsfy/commit/501c0efcbe7b4ee1f71f637dd6854ed23bccffee))
* **history:** the search could find what is written on the screen in recordings ([382573a](https://github.com/aenzenith/glimpsfy/commit/382573a647f973a7ed2672b5d65f30bc2cace73b))
* **pin:** a part of a window could be pinned live ([6a28ce0](https://github.com/aenzenith/glimpsfy/commit/6a28ce0d2044eebfdf405ba3d5ffa086e5e201e7))
* **shelf:** captures could gather on a shelf at the edge of the screen ([1e9e9ad](https://github.com/aenzenith/glimpsfy/commit/1e9e9ad267884ff7bb1c35287cdc5074ea906809))


### Bug Fixes

* **agents:** an agent's request could take over a capture of another kind ([9b2e84d](https://github.com/aenzenith/glimpsfy/commit/9b2e84d265d7d58324d4bb67e28c2df096e1326a))
* **annotate:** a spoken note could be missing from the copied image ([f39b205](https://github.com/aenzenith/glimpsfy/commit/f39b205420c2fbb99a272a622f580d2b2d088995))
* **capture:** a selection could go to another purpose than its own ([e076644](https://github.com/aenzenith/glimpsfy/commit/e076644a706f66f43b443edecc8c00eec6b22f3c))
* **capture:** an interval series seemed to run on after its folder could not be written ([ac525f3](https://github.com/aenzenith/glimpsfy/commit/ac525f32560c61a9fd64a992be6eed87b804ce8c))
* **editor:** Retake named the wrong reason when a text model was missing ([a058012](https://github.com/aenzenith/glimpsfy/commit/a0580129f8016ca3905ea9879842e438f3a0bf89))
* **editor:** single-key shortcuts did nothing after the zoom menu was used ([f0522fb](https://github.com/aenzenith/glimpsfy/commit/f0522fb4daa97ac736331e6d6691370cbccbd62c))
* **history:** deleted text stayed readable in the database file ([20fc388](https://github.com/aenzenith/glimpsfy/commit/20fc388b9e17e185dfcba3f935341b79d9334e50))
* **history:** deletion from the host was offered where the host cannot delete ([f2b1961](https://github.com/aenzenith/glimpsfy/commit/f2b1961621a6a3140ea73956bf8d23055a3897d3))
* **history:** recordings could stay unread for on-screen text ([667c595](https://github.com/aenzenith/glimpsfy/commit/667c59524a36268d5ce76d155b9ddc0e238d6df7))
* **ocr:** Smart Redaction missed a secret behind another name on the same line ([d75ad99](https://github.com/aenzenith/glimpsfy/commit/d75ad9942f5c055cc1083997c46ca43b95a4e9ea))
* **pin:** a live pin stayed old after a quick pause and resume ([7672cc0](https://github.com/aenzenith/glimpsfy/commit/7672cc0ccdb5ac275e63bb918f2ac902f408d604))
* **record:** a still screen's only picture could be lost ([753175d](https://github.com/aenzenith/glimpsfy/commit/753175d0b5893938da06c2a8e77e2159942980f4))
* **record:** exports on Linux lost a still picture at a cut ([9cc79cf](https://github.com/aenzenith/glimpsfy/commit/9cc79cf1ddb4ec555add9f71ecaaa13cdb04b6f0))
* **record:** leaving a word unchanged moved Japanese and Chinese words into the first one ([8cf9f00](https://github.com/aenzenith/glimpsfy/commit/8cf9f00f7225e89129175a74dc2119369a5635aa))
* **settings:** global shortcuts could stay off after a shortcut was being recorded ([1f31734](https://github.com/aenzenith/glimpsfy/commit/1f31734e2c9234b3b6908b75a4a8013d802a6dea))
* **shelf:** a dragged image landed wrong when one above it left ([d22357a](https://github.com/aenzenith/glimpsfy/commit/d22357a33be3815bd0cb408f5db148db61307b4d))
* **shelf:** images dragged out together were deleted when the app quit ([d90413e](https://github.com/aenzenith/glimpsfy/commit/d90413e720df8452a969659b18f4754c6f3a6547))
* **toast:** a closed upload or export came back with its next progress report ([7a4ad08](https://github.com/aenzenith/glimpsfy/commit/7a4ad0851f1549c7692aad54d42b09854d51f2b3))
* **update:** a check without an answer was repeated only a day later ([9977291](https://github.com/aenzenith/glimpsfy/commit/9977291cfc6116ce4e69f8e708be7d875e170316))
* **windows:** Glimpsfy's windows could stay hidden after a capture ([bee9f9d](https://github.com/aenzenith/glimpsfy/commit/bee9f9d211efb0ab98d3dca0f90e37b4a7e46fbf))


### Performance

* **record:** the menu bar glyph was drawn again four times a second ([d5322db](https://github.com/aenzenith/glimpsfy/commit/d5322db332f5b8c23945477ef63541aa531232e8))

## [0.9.0](https://github.com/aenzenith/glimpsfy/compare/v0.8.1...v0.9.0) (2026-12-24)


### Features

* **history:** the search could find what is said in recordings ([a9e45f6](https://github.com/aenzenith/glimpsfy/commit/a9e45f664c9f3757565c5e777f4bfa9ea47294e7))
* **retake:** an older capture could be taken again with its drawings carried over ([03bd5d7](https://github.com/aenzenith/glimpsfy/commit/03bd5d73ca5db6c0640a26cd4ef4c9698038e0c6))

## [0.8.1](https://github.com/aenzenith/glimpsfy/compare/v0.8.0...v0.8.1) (2026-12-24)


### Bug Fixes

* **agents:** agents were told to wait for approval while asking was off ([9bacf24](https://github.com/aenzenith/glimpsfy/commit/9bacf245f37a80f33625a7eca6b0a552ec36ad62))

## [0.8.0](https://github.com/aenzenith/glimpsfy/compare/v0.7.3...v0.8.0) (2026-12-23)


### Features

* **agents:** agents could be allowed to capture without asking ([c499b29](https://github.com/aenzenith/glimpsfy/commit/c499b29453e9c1213993237bce73d4ca1edf0fa8))

## [0.7.3](https://github.com/aenzenith/glimpsfy/compare/v0.7.2...v0.7.3) (2026-12-23)


### Bug Fixes

* **windows:** the app's windows came up white before their page was drawn ([c33e736](https://github.com/aenzenith/glimpsfy/commit/c33e7361d67ba0b9c662cce70020105557689d1e))

## [0.7.2](https://github.com/aenzenith/glimpsfy/compare/v0.7.1...v0.7.2) (2026-12-23)


### Bug Fixes

* **annotate:** changing one option of an object reset its other options ([309bcbb](https://github.com/aenzenith/glimpsfy/commit/309bcbba487bbf3f1653c5f25b3cbc3595e74ef8))
* **editor:** drawings made while a file was being saved counted as saved ([db413a4](https://github.com/aenzenith/glimpsfy/commit/db413a4592a0d4199cfa9b74ef763952667c1d1e))
* **editor:** the Text tool closed its field on the click that opened it ([2482f19](https://github.com/aenzenith/glimpsfy/commit/2482f19141825b12561eb12c9ca96994d53b575f))
* **history:** uploads to a host that was not confirmed yet always failed ([206fc1d](https://github.com/aenzenith/glimpsfy/commit/206fc1d2e2de50e8579487ebc5409bb592332dfb))
* **overlay:** a stray click beside the selection threw its drawings away ([37196ea](https://github.com/aenzenith/glimpsfy/commit/37196ea052cc3f247c1863a543300f561b8ca477))
* **settings:** leaving Text recognition cancelled a model download ([09f607f](https://github.com/aenzenith/glimpsfy/commit/09f607f0312e18eade41cf375bdc576c8db67af9))
* **settings:** the camera bubble offered a Medium size that looked like Small ([0a61a56](https://github.com/aenzenith/glimpsfy/commit/0a61a56be8674d012f78fb435025f1d82964fe0b))
* **update:** restarting for an update cut a running recording ([4a70280](https://github.com/aenzenith/glimpsfy/commit/4a70280695f856675441c732477aca71136167e5))

## [0.7.1](https://github.com/aenzenith/glimpsfy/compare/v0.7.0...v0.7.1) (2026-12-14)


### Bug Fixes

* **capture:** a picked window kept the moment the screen froze ([89811ec](https://github.com/aenzenith/glimpsfy/commit/89811ec4a7eeba4dd351ca9128de6b46c0f724f5))
* **record:** kept uploads and exports tied to the intended recording ([269562f](https://github.com/aenzenith/glimpsfy/commit/269562f697b3d6b61841c00175db68d9c8b264cc))

## [0.7.0](https://github.com/aenzenith/glimpsfy/compare/v0.6.2...v0.7.0) (2026-12-13)


### Features

* **record:** Save in the trim window could replace the original recording ([d3ffb24](https://github.com/aenzenith/glimpsfy/commit/d3ffb24935f285d293f80730acea3adb55e6a5c0))
* **settings:** the recordings and save folders could be opened in Finder ([eac5c3c](https://github.com/aenzenith/glimpsfy/commit/eac5c3c88527bd3a00f2d9bc999f20fb8c885925))


### Performance

* **annotate:** drawing or moving a blur no longer froze the editor ([d5c4709](https://github.com/aenzenith/glimpsfy/commit/d5c470969e52e5e04565b16d2056255df11e7758))
* **capture:** an open Glimpsfy window slowed only its own display ([47d3b87](https://github.com/aenzenith/glimpsfy/commit/47d3b8700da6bd80b5483917ec0544e1edc9c20c))
* **editor:** an image opened in the editor in 43 ms instead of 200 ms ([6d7fe51](https://github.com/aenzenith/glimpsfy/commit/6d7fe517fcc6517e4b9074dbd8ed849e8dd14392))
* **history:** a search showed its first results sooner ([c883699](https://github.com/aenzenith/glimpsfy/commit/c88369953d83291f4e24ddeef370e817438e3339))
* **ocr:** panning the editor with the text layer open no longer stuttered ([d358f2a](https://github.com/aenzenith/glimpsfy/commit/d358f2a29c5930cba955ad3b9782237a522061d8))
* **output:** a saved PNG took a third of the time to write ([5c1e710](https://github.com/aenzenith/glimpsfy/commit/5c1e71083baab96657cc49afadb6caa66bdda11b))
* **recorder:** drawing on the film no longer slowed with each stroke ([cf4dd55](https://github.com/aenzenith/glimpsfy/commit/cf4dd555f463fa52b7809727188493c1ee5c047c))

## [0.6.2](https://github.com/aenzenith/glimpsfy/compare/v0.6.1...v0.6.2) (2026-12-08)


### Bug Fixes

* **ocr:** the Copy all text chip no longer hid under the overlay's tool bar ([b33737c](https://github.com/aenzenith/glimpsfy/commit/b33737cc39d55cc0f9f836b9ce06500e0d707f89))

## [0.6.1](https://github.com/aenzenith/glimpsfy/compare/v0.6.0...v0.6.1) (2026-12-04)


### Bug Fixes

* **agents:** one click on the approval card answered one request only ([a33c410](https://github.com/aenzenith/glimpsfy/commit/a33c410560e27276683001aa5d37456f10bacff4))
* **capture:** Esc while a scrolling capture started no longer left its stream running ([aa94986](https://github.com/aenzenith/glimpsfy/commit/aa9498608709458e854e75e73418df53cf601cf0))
* **cli:** on macOS a command-line capture without a selection waited for the approval card ([a33c410](https://github.com/aenzenith/glimpsfy/commit/a33c410560e27276683001aa5d37456f10bacff4))
* **editor:** an image arriving while the editor asked about another no longer broke Save ([b909f00](https://github.com/aenzenith/glimpsfy/commit/b909f0060ff3053b6cfda460129e0648510c13b1))
* **history:** Clear history kept a running interval series and an export into the item's own folder was saved ([38dd3b6](https://github.com/aenzenith/glimpsfy/commit/38dd3b67004da4c7fc43e4f2198d5da72f7f89c1))
* **macos:** the single-instance socket moved out of /tmp into a folder only the user can reach ([a33c410](https://github.com/aenzenith/glimpsfy/commit/a33c410560e27276683001aa5d37456f10bacff4))
* **record:** a cut export on Windows kept every frame of each kept part once ([56e37f5](https://github.com/aenzenith/glimpsfy/commit/56e37f535d7e76332cd68c8df43c3cff2de197fe))
* **record:** audio counted toward the full-disk stop and stale part files no longer spoiled an export ([fe060e4](https://github.com/aenzenith/glimpsfy/commit/fe060e492db7488915899d75c1f4ba2e82f8f572))
* **settings:** an edit made while a settings save was pending was no longer lost or applied twice ([dcc4ae6](https://github.com/aenzenith/glimpsfy/commit/dcc4ae65912de08019b232f8053f504f206c05c7))
* **settings:** one unreadable Send to app entry no longer emptied the list ([7f3ae03](https://github.com/aenzenith/glimpsfy/commit/7f3ae03e150172ae23e62fd7ab269d9554b43faf))
* **ui:** letter shortcuts worked on non-Latin keyboard layouts ([5860bee](https://github.com/aenzenith/glimpsfy/commit/5860bee8ae239c7843283c4ca07ca5417460573e))
* **upload:** a token in a .sxcu request URL moved to the keychain and imports no longer lost secrets ([4a886f1](https://github.com/aenzenith/glimpsfy/commit/4a886f1587221d0399ec7412746f4ce58fdd75b9))
* **upload:** a token typed into the custom host's request URL in Settings moved to the keychain ([13ab142](https://github.com/aenzenith/glimpsfy/commit/13ab14264fb060dfd147acaf0ae0ff372e726497))
* **upload:** computed secrets stayed out of error text and a link that carried a token was refused ([6ed9998](https://github.com/aenzenith/glimpsfy/commit/6ed9998dfff75e52b6f461d38012ce72d5908cac))

## [0.6.0](https://github.com/aenzenith/glimpsfy/compare/v0.5.1...v0.6.0) (2026-11-26)


### Features

* **annotate:** the Magnifier tool (Z) enlarged a detail inside the capture ([fe2f6b6](https://github.com/aenzenith/glimpsfy/commit/fe2f6b69d4528c3a8cc0112bee4b9336dc299643))
* **popover:** rarer capture tools moved into a More menu at the end of the mode strip ([b5e25eb](https://github.com/aenzenith/glimpsfy/commit/b5e25eba920c3875f5c0fe9685f1181f63cc98c6))
* **record:** exports carried subtitles from the transcript ([3c129d9](https://github.com/aenzenith/glimpsfy/commit/3c129d9e193937f97d7a4b2a06b92350b25686b0))


### Bug Fixes

* **overlay:** the pointer stayed hidden after Esc closed the colour picker ([8dafd3f](https://github.com/aenzenith/glimpsfy/commit/8dafd3fd65ada7cea9f5c5617bee3657cba006f3))
* **record:** the subtitle track compiled on Linux, where gstreamer made a u64 comparison ambiguous ([865203e](https://github.com/aenzenith/glimpsfy/commit/865203e4e212200d19b0eec11071585da08f7709))

## [0.5.1](https://github.com/aenzenith/glimpsfy/compare/v0.5.0...v0.5.1) (2026-11-24)


### Bug Fixes

* **shortcuts:** the Print Screen key no longer opened the Windows screen capture next to Glimpsfy ([245c0c7](https://github.com/aenzenith/glimpsfy/commit/245c0c7ec11c151298077047ef0f773f441247a1))

## [0.5.0](https://github.com/aenzenith/glimpsfy/compare/v0.4.2...v0.5.0) (2026-11-24)


### Features

* **settings:** the settings sidebar showed the version and the update check at its foot ([9b41af1](https://github.com/aenzenith/glimpsfy/commit/9b41af1ae9612945457b98024555a8d1d6614e98))


### Bug Fixes

* **beautify:** the capture's beautify panel showed its preview as soon as it opened ([858e77d](https://github.com/aenzenith/glimpsfy/commit/858e77d6a97c6fecc59475994ad631e4cdfcc445))
* **settings:** the About table and long section names no longer overflowed the settings window ([bfdb51f](https://github.com/aenzenith/glimpsfy/commit/bfdb51f1dcb22a1bdfb9173dc56b88843d64e5b3))

## [0.4.2](https://github.com/aenzenith/glimpsfy/compare/v0.4.1...v0.4.2) (2026-11-24)


### Bug Fixes

* **scroll:** scrolling captures no longer repeated parts of the page ([b1a0708](https://github.com/aenzenith/glimpsfy/commit/b1a070829b0f868802543094ba000da6a910ea5b))

## [0.4.1](https://github.com/aenzenith/glimpsfy/compare/v0.4.0...v0.4.1) (2026-11-23)


### Bug Fixes

* **speech:** the macOS release linked whisper.cpp's version check ([8fe0f89](https://github.com/aenzenith/glimpsfy/commit/8fe0f89116000f8b280e3895e9cfb4d94f523ebf))

## [0.4.0](https://github.com/aenzenith/glimpsfy/compare/v0.3.1...v0.4.0) (2026-11-23)


### Features

* **agents:** a local MCP server let agents ask for captures, each approved on a card ([eabf028](https://github.com/aenzenith/glimpsfy/commit/eabf0282dbf7baf3e3413d69a991a239ed76395f))
* **annotate:** the highlighter, blur, pixelate and spotlight snapped to recognised words ([145cee2](https://github.com/aenzenith/glimpsfy/commit/145cee21cba1797886d139997eb9cb642ef3c298))
* **app:** a copied image could be opened in the editor or pinned ([3f9b539](https://github.com/aenzenith/glimpsfy/commit/3f9b5397db8052fb19b07585696f1045eb0c080a))
* **app:** the app shell ran on Windows and Linux ([9009064](https://github.com/aenzenith/glimpsfy/commit/900906454ed5f01e3dc870fd592bdbdc98ea4836))
* **beautify:** a capture could be framed with padding, a background, a corner and a shadow ([ab0655e](https://github.com/aenzenith/glimpsfy/commit/ab0655ecc1193ba6cead6e8df54676d53211f5f5))
* **capture:** a scrolling capture stitched a scrolled area into one tall image ([13a4e02](https://github.com/aenzenith/glimpsfy/commit/13a4e0200f888e0704b1f9e41eca5502186ad976))
* **capture:** desktop icons and notifications could be left out ([e6ac129](https://github.com/aenzenith/glimpsfy/commit/e6ac129cbf299148f514cadfa0a0ace76ad49789))
* **capture:** HDR content was tone mapped instead of clipped ([bfb5d6e](https://github.com/aenzenith/glimpsfy/commit/bfb5d6e2d3cf148950dffc22438d1e90cfc3f684))
* **capture:** interval capture saved frame series, and recordings stopped at a time limit ([f532fa5](https://github.com/aenzenith/glimpsfy/commit/f532fa52030fd75bf69bd16c2705c59cf79e8987))
* **capture:** screens and windows were captured on Windows and Linux ([b5f2657](https://github.com/aenzenith/glimpsfy/commit/b5f26571a1d5de8d35456d3473342742de25aa54))
* **capture:** translucent windows were filled and could get a border ([5457ab2](https://github.com/aenzenith/glimpsfy/commit/5457ab280db1869bc213dd1947f0287ce3a01d73))
* **cli:** a command line and glimpsfy:// links started captures ([e3bb6c9](https://github.com/aenzenith/glimpsfy/commit/e3bb6c98168074160036dd6fda3d33affeb53023))
* **editor:** Remove background lifted subjects off the image with Vision, and the overlay copied them as a transparent PNG ([fcb17c4](https://github.com/aenzenith/glimpsfy/commit/fcb17c48dee15ecf23a36e59e9900f5a54945914))
* **history:** deleted captures went to the Recycle Bin and the freedesktop Trash ([7e2816f](https://github.com/aenzenith/glimpsfy/commit/7e2816f0d6d9c9ea1cac9e3f21ed09c12dfbc322))
* **history:** selected captures were combined onto one canvas and opened in the editor ([2ca8ebf](https://github.com/aenzenith/glimpsfy/commit/2ca8ebfb3073f9e6346bd8063dcf601ed92167b2))
* **ocr:** phone numbers, emails, links and dates in text got actions ([1fc2626](https://github.com/aenzenith/glimpsfy/commit/1fc2626cd50626eae77c8fae296c5cade2a9bdb2))
* **ocr:** recognised tables could be copied as TSV or Markdown ([c95998c](https://github.com/aenzenith/glimpsfy/commit/c95998c9a296e6c63581ded9348cb835b64cbdc3))
* **ocr:** smart redaction listed sensitive text and redacted it in one step ([4777d52](https://github.com/aenzenith/glimpsfy/commit/4777d528d9d4f9d2770db1a8572172d32abd4366))
* **ocr:** text and codes were read on Windows and Linux ([a09996e](https://github.com/aenzenith/glimpsfy/commit/a09996eaff127bffcc36a6be7b79d0d4b5e8de9d))
* **output:** a {text} token put the first line of text into file names ([d85b28f](https://github.com/aenzenith/glimpsfy/commit/d85b28fab137512fc562907b2523b6db7487387c))
* **output:** a capture's path could be copied and the capture sent to a chosen app ([6fa236d](https://github.com/aenzenith/glimpsfy/commit/6fa236d180b352ec0afe948b45c879f8d719dd5d))
* **output:** saved PNGs came out smaller without a pixel changing ([bd3e4f5](https://github.com/aenzenith/glimpsfy/commit/bd3e4f5b47a9bf1b81858c9cff485cdc6632b534))
* **overlay:** a colour picker copied the colour under the pointer and compared contrast ([f47384f](https://github.com/aenzenith/glimpsfy/commit/f47384f338bffd67b7beb5d849bc91b8253a1115))
* **overlay:** a screen ruler measured distances and element sizes on the frozen screen ([da7610e](https://github.com/aenzenith/glimpsfy/commit/da7610e097fb03cf2cd265626276b6e7fe8b025a))
* **overlay:** the size label opened ratio and size presets ([e69f2fb](https://github.com/aenzenith/glimpsfy/commit/e69f2fbb75632874267db1536cfac5c78f554c8a))
* **recorder:** a recording could be cut by its text, filler words and long silences included ([c6ed9b5](https://github.com/aenzenith/glimpsfy/commit/c6ed9b523c4dddc40d06b40619d67142f71398ab))
* **record:** recordings were made and read back on Windows and Linux ([672c53e](https://github.com/aenzenith/glimpsfy/commit/672c53ea2778bf46e7c2913b4881f55c3e38fe85))
* **record:** takes got drawing on screen and a spotlight ([784ff52](https://github.com/aenzenith/glimpsfy/commit/784ff52c04dd9fbc83ddf3edd9abb0d08c2bef91))
* **settings:** uploads and all network use could be switched off ([7a833a0](https://github.com/aenzenith/glimpsfy/commit/7a833a05af6faacf066e593b35643cd5f5d69472))
* **upload:** upload keys were kept in the Credential Manager and the Secret Service ([f29d911](https://github.com/aenzenith/glimpsfy/commit/f29d9117887b01e1591be7fc1e69fd04af0b76fb))


### Bug Fixes

* **ci:** Linux jobs installed libunwind-dev and gated macOS-only code ([9472643](https://github.com/aenzenith/glimpsfy/commit/94726430a8f6ac24af55c87c83868865559d8cb9))
* **windows:** macOS-only agent, scroll and send code was gated ([e13cf5f](https://github.com/aenzenith/glimpsfy/commit/e13cf5fffe19cea4bb9f14238707ba65c3823e2c))

## [0.3.1](https://github.com/aenzenith/glimpsfy/compare/v0.3.0...v0.3.1) (2026-11-20)


### Bug Fixes

* **popover:** the panel eased between heights and its surfaces were refined ([dd5b3bb](https://github.com/aenzenith/glimpsfy/commit/dd5b3bbd97b35475471d60158d8569f4eb4c6f38))

## [0.3.0](https://github.com/aenzenith/glimpsfy/compare/v0.2.3...v0.3.0) (2026-11-20)


### Features

* **popover:** the picked capture got a large preview and labelled actions ([2574ef3](https://github.com/aenzenith/glimpsfy/commit/2574ef36389e024be98e737245a40908bc07c1c9))

## [0.2.3](https://github.com/aenzenith/glimpsfy/compare/v0.2.2...v0.2.3) (2026-11-20)


### Bug Fixes

* **capture:** captures failed while ScreenCaptureKit was busy ([#7](https://github.com/aenzenith/glimpsfy/issues/7)) ([da871f2](https://github.com/aenzenith/glimpsfy/commit/da871f2c1f88742b438ace075ef9d830ec4ebd4b))

## [0.2.2](https://github.com/aenzenith/glimpsfy/compare/v0.2.1...v0.2.2) (2026-11-18)


### Bug Fixes

* **capture:** a display whose page failed closed the capture later ([3f726fa](https://github.com/aenzenith/glimpsfy/commit/3f726fa259d7e5b988347492d15e4bcc76e2edb6))
* **firstrun:** replacing the macOS keys could leave Capture area keyless ([333ae74](https://github.com/aenzenith/glimpsfy/commit/333ae748265eedccd9fe36cf1329099820c1bb37))
* **history:** an upload ending after its entry was deleted lost its link ([e596300](https://github.com/aenzenith/glimpsfy/commit/e59630050069bc285bd51b72862a796c8d530a07))
* **history:** background text recognition kept an old image's text ([56e9c65](https://github.com/aenzenith/glimpsfy/commit/56e9c65f7153e372f31bb5492eb80625b77ecccc))
* **history:** export skipped long names and could replace a file ([05c1fdf](https://github.com/aenzenith/glimpsfy/commit/05c1fdf5b6629dc1ce8f938576fea239b490e471))
* **history:** search missed Chinese and Japanese words inside a sentence ([66c8a16](https://github.com/aenzenith/glimpsfy/commit/66c8a169137b9c568c2bd2f28756b986b1bd5176))
* **history:** upload and drag-out sent the older saved file of an entry ([edad402](https://github.com/aenzenith/glimpsfy/commit/edad402bd8f20707c978833af950f2f5d2799e09))
* **ocr:** the text layer could show text read before a redaction ([a1297fa](https://github.com/aenzenith/glimpsfy/commit/a1297fa497e072eaa4ddc25c9b83bce55caac629))
* **output:** a long title pushed {counter} out and later saves failed ([f4f6fe1](https://github.com/aenzenith/glimpsfy/commit/f4f6fe1a11934f9398eabf0da3f2122695854d20))
* **output:** saving all displays stopped at the first file that failed ([4d6cd66](https://github.com/aenzenith/glimpsfy/commit/4d6cd6666975d3b0f3baa40750ce721ee15030be))
* **pin:** saved captures did not pin and editor pins took a wrong scale ([867d46d](https://github.com/aenzenith/glimpsfy/commit/867d46d8bdaac3ae8b722e3b55dd1de66d22f10a))
* **record:** a quit during a take cut its file and kept it from history ([719623a](https://github.com/aenzenith/glimpsfy/commit/719623a72ea4c3c213136e82b478f3e46dc0d9ef))
* **record:** a source first heard late in a take landed twice as late ([aa3d065](https://github.com/aenzenith/glimpsfy/commit/aa3d065039c00f3724697a051510211f1b39cc73))
* **recorder:** the End key left the tail of a take out of the trim ([dd9952f](https://github.com/aenzenith/glimpsfy/commit/dd9952f2f3078488494f65d76832454dc166e800))
* **record:** Keep resumed a take the user had paused ([ce679cb](https://github.com/aenzenith/glimpsfy/commit/ce679cbe2cf18ab84a2e8f32960083c121311f5f))
* **settings:** an object where a plain value belongs reset all settings ([13811ea](https://github.com/aenzenith/glimpsfy/commit/13811ea2b5627c4d2a8907d0c3f75f302e842fbf))
* **shortcuts:** a key pressed as a countdown ended could freeze the app ([bc49b67](https://github.com/aenzenith/glimpsfy/commit/bc49b67824bb3ae5a5c4f84abce9075de5683945))
* **upload:** a .sxcu file with deeply nested calls crashed the app ([ea67fae](https://github.com/aenzenith/glimpsfy/commit/ea67fae6e66b8bd3cdda3f9c54057b93c2c0e514))
* **upload:** an untouched URL template blocked the custom uploader ([f9aecd2](https://github.com/aenzenith/glimpsfy/commit/f9aecd27f52a2d9dd3280fc51fc0c94cc12000cb))
* **upload:** consent to an https host covered the same host over http ([b7cb7fe](https://github.com/aenzenith/glimpsfy/commit/b7cb7fe7b7ba3985791633ef263473518117ef82))
* **upload:** empty .sxcu values went unsent and file names broke URLs ([5d69a4c](https://github.com/aenzenith/glimpsfy/commit/5d69a4ca38ed3470983c38114a03cc15447746fa))
* **upload:** keychain and consent failures showed the wrong error ([92dfaab](https://github.com/aenzenith/glimpsfy/commit/92dfaab0e125459b393eb5f43723ae07b3d16cb1))

## [0.2.1](https://github.com/aenzenith/glimpsfy/compare/v0.2.0...v0.2.1) (2026-11-18)


### Bug Fixes

* **capture:** a display plugged in during a capture showed the live desktop ([d64024a](https://github.com/aenzenith/glimpsfy/commit/d64024aa7ad4b2b655bb7f31135f5aee27c26cb4))
* **macos:** a Space switch froze the selection and slowed later captures ([3addc5f](https://github.com/aenzenith/glimpsfy/commit/3addc5f5717f41e342b66e5d2dd91601beb949ec))
* **output:** Save as could replace an existing file ([d0412c2](https://github.com/aenzenith/glimpsfy/commit/d0412c292448f19c229d869f297dafae4a1caa44))
* **record:** a cancel while the stream opened left it recording ([6578ef9](https://github.com/aenzenith/glimpsfy/commit/6578ef9f6abc729669beb4931c893a27019a6e17))


### Performance

* **overlay:** the selection moved without repainting the display ([bfec5e3](https://github.com/aenzenith/glimpsfy/commit/bfec5e39bc40563d674465791edb978dea19eff0))
* **webview:** pages loaded one language and woke less often ([478c42a](https://github.com/aenzenith/glimpsfy/commit/478c42ac03daaf7908851a3b875901fff19fe1cf))

## [0.2.0](https://github.com/aenzenith/glimpsfy/compare/v0.1.0...v0.2.0) (2026-11-17)


### Features

* **annotate:** hover frames, Cmd+A group selection and Cmd to draw over ([81d5bfd](https://github.com/aenzenith/glimpsfy/commit/81d5bfd290639bbcf10e362997f565f3d356da3e))
* **design:** chosen controls on glass became a raised lens ([a10f836](https://github.com/aenzenith/glimpsfy/commit/a10f83601ced3cecba755746d18e60c1593cc2a0))
* **editor:** tools moved to a side rail and options to a floating bar ([22b1dfa](https://github.com/aenzenith/glimpsfy/commit/22b1dfa0485b8c179d2003467757b3590729c940))
* **pin:** controls on a fading scrim that leaves with the pointer ([8db6ae6](https://github.com/aenzenith/glimpsfy/commit/8db6ae67879475b544c1fb21d659a4d003045b12))
* **toast:** compact toasts at the bottom right over native glass ([e375642](https://github.com/aenzenith/glimpsfy/commit/e3756422c508765843dbe4cb91336a5579ed843d))


### Bug Fixes

* **macos:** a capture opened on another Space after the displays changed ([f824012](https://github.com/aenzenith/glimpsfy/commit/f824012f2d4422891cd425d215ef5153841d5774))
* **overlay:** copy and save failed after the pointer changed display ([e3be62d](https://github.com/aenzenith/glimpsfy/commit/e3be62d15eca25879b146f6d3cef273319f79f16))
* **popover:** picked thumbnails no longer lifted under the pointer ([561fcf2](https://github.com/aenzenith/glimpsfy/commit/561fcf2d104965c492d370d781ba8947e11048bf))
* **recorder:** export buttons overflowed the review panel ([573387f](https://github.com/aenzenith/glimpsfy/commit/573387f3f764f2b111540966442c65e7f32bbfd9))
* **record:** setup bar lacked its glass and jumped as menus opened ([6425ff7](https://github.com/aenzenith/glimpsfy/commit/6425ff7a5fdef08bec400b7120042176a6fc3ebe))
* **webview:** a capture dropped on the popover replaced its page ([8c6fc85](https://github.com/aenzenith/glimpsfy/commit/8c6fc85c26a1537353c43747a7488e333921c4ba))
* **windows:** menu bar windows opened on the main display ([94fb67b](https://github.com/aenzenith/glimpsfy/commit/94fb67b09cc6f2f60f2e88f6f3489e7135ef23e0))

## 0.1.0 (2026-11-17)


### Features

* Glimpsfy, the first release ([781e6ee](https://github.com/aenzenith/glimpsfy/commit/781e6ee00d5169c3a5594c3fad95c035c6a1b916))
