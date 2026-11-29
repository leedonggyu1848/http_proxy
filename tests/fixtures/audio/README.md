Audio decoder fixtures are synthetic 440 Hz sine tones generated with FFmpeg 6.1.1:

```sh
ffmpeg -f lavfi -i "sine=frequency=440:duration=1:sample_rate=16000" -ac 1 -ar 16000 \
  -b:a 16k -map_metadata -1 -fflags +bitexact -flags:a +bitexact tone.mp3
ffmpeg -f lavfi -i "sine=frequency=440:duration=0.25:sample_rate=8000" -ac 1 -ar 8000 \
  -c:a pcm_u8 -map_metadata -1 -fflags +bitexact -flags:a +bitexact tone.wav
ffmpeg -f lavfi -i "sine=frequency=440:duration=0.5" -ac 1 -c:a libvorbis \
  -map_metadata -1 -fflags +bitexact tone.ogg
```

`tone.ogg` is an Ogg Vorbis file the inspector does not play.
