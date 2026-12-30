# Mimi

Live translated subtitles: captured audio is recognized into a source **Transcript** and translated into a target language.

## Language

**Source Language**:
The one spoken language recognition is set to hear in an **Audio Source**.
_Avoid_: input language, speech language

**On-device Provider**:
A speech recognition provider that runs on the user's own device with no cloud service. Currently Apple Speech (macOS) and **TinyAsr**.
_Avoid_: local provider, offline mode

**TinyAsr**:
The on-device **Provider** backed by the tinyasr recognizer. It recognizes exactly one **Source Language** per session and never chooses among languages itself.

**Language Pack**:
A set of TinyAsr model files covering a fixed group of languages; the unit of download, installation and deletion. A single **Language Pack** serves every **Source Language** it covers.
_Avoid_: model, voice model, speech model

**Pack Status**:
Whether a **Language Pack** is Not installed, Downloading, or Installed on the device.

**Source Language Mapping**:
The resolution of a **Source Language** to its **Language Pack** and the language code TinyAsr recognizes it as. Variants TinyAsr does not distinguish collapse to one code; languages with no mapping are not offered for TinyAsr.
