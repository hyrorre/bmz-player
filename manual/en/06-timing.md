# Timing and latency

Use this page if you keep getting FAST or SLOW even when you feel on time, or if the sound seems delayed.
Delay depends on your computer, monitor, and audio device, so adjust the settings for your setup.

It is easier to get good results in this order:

1. Reduce audio delay
2. Reduce display delay
3. Adjust the timing

## 1. Reduce audio delay

Adjust these in Settings → **Audio**. Press **Apply** after changing them.

### Buffer size

This is how much audio is processed at once. A smaller buffer reduces delay, but if it is too small the sound crackles.
Set **Buffer size mode** to **Fixed**, then choose the smallest value that plays cleanly.
We recommend starting with the 128 or 64 preset.

### On Windows

When **Backend** is WASAPI, you can change the **Output mode**.

| Output mode | Description |
| --- | --- |
| Shared | Other apps can play sound at the same time. Delay is larger |
| Shared low latency | Other apps can still play sound, with less delay. Requires Windows 10 or later |
| Exclusive | Only BMZ Player plays sound. This gives the lowest delay, but other apps go silent |

If your audio device supports ASIO, choosing ASIO as the **Backend** may reduce delay further.
With ASIO, the buffer setting in the device driver may take priority.

## 2. Reduce display delay

Adjust these in Settings → **Video**.

| Setting | Description |
| --- | --- |
| Sync mode | Choose whether to prevent screen tearing. Preventing it adds a little display delay |
| Frame latency | **Low latency** reduces display delay. Choose **Stable** if the picture stutters |
| Target FPS | The maximum number of frames drawn per second. 0 means no limit |
| Window mode | Fullscreen may reduce display delay |

## 3. Adjust the timing

Do it in this order. First use the audio sync check to match how the notes look (visual offset) to the sound, then let automatic timing adjustment match the input offset while you play.

### 1. Audio sync check (first)

On the normal play screen, a sound plays at a steady interval while notes flow. You match them by eye and ear.

1. On the song select screen press **F1**, press **Audio sync check…** in the **Timing** section of Settings → **Gameplay** or in Settings → **Audio**, then press **Start**. The play screen opens.
2. Make the sound play at the moment a note reaches the judgement line. If the note reaches the line before the sound, use "Later" (**←** / **↓**); if after, "Earlier" (**→** / **↑**). You can drag the panel.
3. Press **Use this value** to return to song select, choose the key modes and press **Apply**. Nothing changes until you do.

- Use the speakers or headphones you usually play with.
- You do not need to press along. If you do, presses are judged as in a normal play and the panel shows how early or late they are. This is for reference only, and nothing is recorded.
- Green number and lane cover changes made during the check are not saved.
- There is no play screen for the check in 4K, 6K and 8K. Adjust in another key mode and select them as targets.
- It is not available while the master or BGM volume is 0, or while you are in an arena room.

### 2. Automatic timing adjustment (recommended)

In the **Timing** section of Settings → **Gameplay**, set **Value moved by automatic timing adjustment** to **Input offset**, then turn automatic timing adjustment on. The button shown after you apply the audio sync check does the same.
Play a few songs with it on, and the input offset is adjusted little by little to follow your results. Turn it off when it feels right. During play, **0** turns it on and off.

- While it moves the input offset, the judgement timing number on the play screen does not change. See **Input offset** in the settings.
- The default is **Visual offset**. In that case how the notes look changes little by little.

### 3. Adjusting by hand

Use the two settings below.

#### Visual offset

This shifts when notes appear to reach the judgement line, relative to the sound.
Change **Visual offset** in the **Timing** section of Settings → **Gameplay**. During play, press **3** / **9** to change it by 1 ms.

- If you get many **FAST**, adjust it in the minus direction.
- If you get many **SLOW**, adjust it in the plus direction.

Use this when you want to match your timing to what you see.

#### Input offset

This shifts when key and button presses are judged, relative to the sound.
Use it when your input device itself is delayed, such as some controllers.
If you get many SLOW, adjust it in the minus direction. If you get many FAST, adjust it in the plus direction.
This is the opposite direction from the visual offset.
With a plus offset, the sound and light when you press and the judgement display also come later by the same amount.

We recommend setting the visual offset with the audio sync check and the input offset with automatic timing adjustment. If you change both by a lot by hand, it becomes hard to tell which one is causing the problem.

## FAST / SLOW display

FAST is shown when you hit too early, and SLOW when you hit too late.
Choose which judgements show it with **FAST/SLOW display mode** in the **Timing** section of Settings → **Gameplay**.

| Mode | Judgements that show FAST / SLOW |
| --- | --- |
| Auto | Every judgement except PGREAT. This matches beatoraja |
| Threshold (ms) | Every judgement except PGREAT, plus a PGREAT that is off by at least the threshold |

In **Threshold (ms)** mode, **FAST/SLOW display threshold (ms)** sets how far off a PGREAT must be to show it. Set it to 0 to show FAST/SLOW for any early or late hit.
A PGREAT below the threshold also hides the timing in ms that the skin shows.

You can change the same settings with **FAST/SLOW MODE** and **FAST/SLOW LIMIT** in **Settings → Timing** on the song select screen.
