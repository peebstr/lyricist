<p align="center"><img src="local.lyricist.svg" width="112" alt=""></p>

<h1 align="center">Lyricist</h1>

<p align="center">A Linux app that makes word by word lyrics for the songs on your computer,<br>and lets you correct them by eye and ear.</p>

<p align="center"><a href="#install">Install</a> · <a href="#correct-a-song">Correct a song</a> · <a href="#limits">Limits</a> · <a href="#development">Development</a></p>

<p align="center"><img src="docs/images/editor.png" width="820" alt="The editor: lines on the left, the current line in large text, and the waveform of the voice with a word under each part"></p>

## Make lyrics

Pick a song and press `Ctrl+Enter`. Lyricist takes the voice out of the music, finds the words, and works out when each one is sung. A three-minute song takes a little over a minute on my RX 6800.

It looks for the words in the song's own tag first, then on [LRCLIB](https://lrclib.net). You can also paste them. If there are none, it writes them down from the audio.

I've used it on English, Korean and Japanese songs. Korean and Japanese are also shown in Latin letters.

## Correct a song

Lines the engine isn't sure about are yellow or red, with the reason next to them: a word the models heard differently, or a time they couldn't agree on. Press `N` to go to the next one.

- Listen to the voice alone or the full song, down to a quarter of the speed, and loop a line or a word.
- Drag a word on the waveform, or move it 0.01 s at a time with `,` and `.`.
- Split and join words, change the text of a line, or add a missing one. Lyricist times the new words for you.
- Every change is saved and can be undone.
- When a kanji is sung with an unusual reading, pick the word and press `R`. Type the reading in kana or Latin letters, or take a suggestion. They come from the dictionary, with the ones closest to the singing first.

Press `?` in the app for all the keys.

## Write it into the song

`Ctrl+S` puts the lyrics in the tag of a FLAC, Opus, OGG, MP3 or M4A file. The first time, the untouched song is kept beside it as `.bak`. For other formats, `save .lrc` writes the lyrics to a file beside the song.

The format is enhanced LRC, which has a time for each word:

```
[00:05.12]<00:05.12>Amazing <00:06.80>grace<00:08.30>
```

Backing vocals, the words in brackets, get a `[bg:...]` row with times of their own, so they can go on while the next line is sung:

```
[00:34.72]<00:34.72>Hold <00:35.10>me<00:35.60>
[bg:<00:35.40>(hold <00:35.90>me)<00:36.70>]
[00:36.10]<00:36.10>Don't <00:36.40>let <00:36.62>go<00:37.30>
```

Players that don't know `[bg:...]` leave those words out. A line that is all in brackets is written as a `[bg:...]` row too.

A reading you chose is written after the word, as in `運命《さだめ》`. Kana in brackets straight after a kanji, as in `未来(あす)`, is taken as its reading too.

[Peebify](https://github.com/peebstr/peebify), my music player for iPhone, lights up the words from it. Players that only know plain LRC may show the times inside the text.

## Models

The models page opens by itself the first time and downloads what's missing. All of them together take 5.8 GB. Two are optional. With Qwen, the largest, songs without known lyrics get fewer wrong words. With BS-RoFormer Karaoke, backing vocals are split from the lead and timed on their own.

<p align="center"><img src="docs/images/models.png" width="720" alt="The models page: the models with their size, licence and a remove button"></p>

The app checks the SHA-256 of every download against the one in [`src/models.rs`](src/models.rs).

### Verify the converted models

Two files are downloaded from this repo's [`models` release](https://github.com/peebstr/lyricist/releases/tag/models) instead of from their authors, because the separator needs them in GGUF: `kim-fp16.gguf` (Mel-Band RoFormer) and `karaoke-fp16.gguf` (BS-RoFormer Karaoke). To rebuild both from the authors' files and compare the checksums, with `git`, `curl` and `uv` installed:

```sh
scripts/rebuild-models.sh
```

[GitHub runs the same script](https://github.com/peebstr/lyricist/actions/workflows/models.yml), compares the result with the published files and signs it. To check that signature on a file you have:

```sh
gh attestation verify ~/.local/share/lyricist/models/separation/kim-fp16.gguf --repo peebstr/lyricist
```

This shows that the files are straight conversions. It says nothing about the original models themselves.

Everything runs on your computer, and songs are never uploaded. A lookup on LRCLIB sends the title and artist.

## Install

There are no packages yet, so you build it yourself. On Arch:

```sh
sudo pacman -S --needed rust ffmpeg bubblewrap whisper-cpp llama-cpp ggml-vulkan curl tar \
    gtk4 gst-plugins-base gst-plugins-good ttf-jetbrains-mono
git clone https://github.com/peebstr/lyricist
cd lyricist
./install.sh
```

The script installs into `~/.local` and adds Lyricist to your app launcher. On other distributions you need GTK 4.16 or later and the same programs.

You need a graphics card with Vulkan. Making lyrics used up to 3.6 GB of its memory in my tests, and other things on the screen can stutter while it works.

To uninstall, delete these:

```
~/.local/lib/lyricist
~/.local/bin/lyricist
~/.local/share/applications/local.lyricist.desktop
~/.local/share/icons/hicolor/scalable/apps/local.lyricist.svg
~/.local/share/lyricist
```

The last one holds the models, and also your corrections.

## Without the window

```sh
lyricist song.flac --lrc
lyricist song.flac --lyrics words.txt --tag
```

`lyricist --help` lists the options.

## Limits

- Lyrics written from audio alone need checking. Across six songs, 9 to 33% of the words were wrong, and Korean and Japanese were the hardest.
- With known lyrics the times are much closer. Against eleven songs I checked by hand, 198 of 3,092 words were off by more than 0.1 s, and 64 by more than 0.3 s. One song with many near-identical lines has 32 of those 64. Echoes and adlibs are worse: 31 of 240 were off by more than 0.3 s. Held words like "oh" and "uh" are the usual cause.
- This is a personal project, tested on one computer: CachyOS, Hyprland and an AMD card. NVIDIA and Intel cards are untested.
- The processed sound of the last two songs is kept. Opening an older one takes about 30 seconds, but its lyrics and corrections stay.
- The timing model may only be used for non-commercial purposes.

## Development

```sh
cargo test --release
cargo run --release
```

Set `LYRICIST_DATA` to a folder of your own to keep a test copy away from your real corrections. The two ignored tests need the models, and `corrected_songs` also needs songs with corrected lyrics, which I can't share.

## License

[MIT](LICENSE). The models are downloaded separately and have their own licenses:

- [Mel-Band RoFormer](https://huggingface.co/KimberleyJSN/melbandroformer) by Kimberley Jensen, MIT
- [BS-RoFormer Karaoke](https://huggingface.co/anvuew/karaoke_bs_roformer) by anvuew, GPL-3.0, converted to GGUF
- [Whisper](https://github.com/openai/whisper) large v3, MIT
- [MMS](https://huggingface.co/MahmoudAshraf/mms-300m-1130-forced-aligner) forced aligner, [CC BY-NC 4.0](https://creativecommons.org/licenses/by-nc/4.0/)
- [Qwen3-ASR](https://huggingface.co/Qwen) 1.7B, Apache 2.0
- [UniDic](https://clrd.ninjal.ac.jp/unidic/), BSD

English syllables come from the [CMU Pronouncing Dictionary](https://github.com/cmusphinx/cmudict), which is included under [its own license](data/cmudict.LICENSE).

The ideas and decisions are mine. Claude wrote all the code under my direction, and I haven't read every line of it.
