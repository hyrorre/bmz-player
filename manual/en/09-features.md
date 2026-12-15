# Feature guide

Play against a replay or an IR score, or change how fast a song plays.

## Preview a chart in Viewer

Close any menus or dialogs, then drop a chart onto the song selection screen to autoplay it. Drop another chart onto Viewer to switch charts. Press **Esc** to return to the same song selection screen.

Dropping a chart onto `bmz-player.exe` on Windows or running `bmz-player "chart.bms"` also opens Viewer. Press **Esc** to close a Viewer launched this way. Viewer leaves your library, scores, and replays as they were and makes no IR requests for the chart.

To launch normal play directly, run `bmz-player --play "chart.bms"`. Add `--play` to existing scripts that used the chart path alone for normal play.

## Open a replay file

Add the matching chart to your library, close any menus or dialogs, then drop one `.bmzreplay` file onto the song selection screen.

On Windows, double-click the file or drop it onto `bmz-player.exe` to launch the player. Choose BMZ Player if prompted. To use an existing window, drop the file directly onto the song selection screen.

## G-BATTLE

1. Select a chart on the song select screen and press **Tab** to open the opponent list. On a controller, hold **KEY4**. With 9K song select controls, hold **KEY8**.
2. Pick a saved replay or a player from the IR rankings and confirm to start the battle.

To keep the opponent list open, press **Tab** from the song list. Pressing **Tab** while the list is already open, including when you opened it by holding a key, closes it.

Keep holding the key while you select and confirm an opponent. If the opponent uses an IR replay, hold the key until the replay finishes loading. Releasing the key early closes the list and discards the pending result.

## FREQ

FREQ changes the playback speed of the whole song in semitone steps. 0 is normal speed (100%). Negative values slow the song down and positive values speed it up. For example, -12 plays at half speed and +12 at double speed.

You can change FREQ in any of these places:

- **Settings → Play → Assist / Modifiers → Note Generation → FREQ** in the song list. On a keyboard, press **Enter** to edit the value, press **↑ / ↓** to adjust it, then press **Enter** to confirm.
- **ASSIST / MODIFIERS** in Settings → **Gameplay**.
- The detail panel of the experimental detail options. Turn on **Experimental detail options** in Settings → **Song selection** to use it with supported skins. On the song select screen, press **E1** to open the option panel, then press **E2** to switch to the detail panel. FREQ is the last item.
- The pitch slider of an LR2 skin. If the skin has one, move the slider on the song select screen.

To choose how BGM and key sounds play at the changed speed, use **FREQ AUDIO** right below FREQ in the song list settings or in Settings → **Gameplay**.

| FREQ AUDIO | How sounds play |
| --- | --- |
| FREQUENCY | The pitch changes with the speed |
| SPEED | The pitch stays the same and the length changes. Loading may take longer |
| UNPROCESSED | Sounds play at their original speed and pitch without processing. Slower speeds leave gaps between sounds, and faster speeds can make sounds overlap |

Below 0, the game does not save the score, clear lamp, or replay, or submit the score to IR. DAN courses lock FREQ to 0 and always run at normal speed.
