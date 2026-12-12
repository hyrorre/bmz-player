# Troubleshooting

Common problems and how to fix them. If nothing here helps, report the problem as described at the end of this page.

## Starting and display

### BMZ Player does not start or closes right away

- **Windows**: update your graphics driver. Older versions of Windows may need a Vulkan driver.
- **macOS**: if macOS says the app cannot be opened, see "If macOS says the app cannot be opened" in [Setup](02-setup.md).
- **Linux**: a graphics driver with Vulkan support is required. For the tar.gz version, start `./bmz-player` in the extracted folder.

### The picture stutters or is not smooth

In Settings → **Video**, set **Frame latency** to **Stable**, or set **Target FPS** to your monitor's refresh rate.
Closing other apps may also help.

### A skin is not shown or looks broken

Check Settings → **Skins** for a loading error on that skin.
If some of the skin's folders (such as fonts or images) are missing, it is not shown correctly.
Place the skin as a whole folder, with the same structure it was distributed in.

## Songs and difficulty tables

### Songs do not appear

- Check that the folder with your songs is registered in Settings → **Library**.
- After adding songs, press **F5** on the song select screen, or press **Rescan library**.
- Check that each song is in its own folder. The chart files (such as .bms) and the audio files must be in the same folder.
- Check that a filter is not active on the song select screen, such as **0** (difficulty) or **1** (key mode).

### Songs are missing from a difficulty table, or the table is not updated

Select the difficulty table folder on the song select screen and press **F5** to fetch the table again.
A chart listed in a table cannot be played unless you have it. Select a chart you do not have and confirm to open its download page in your browser.

## Sound

### There is no sound

1. In Settings → **Audio**, check that your device is selected in **Output device**.
2. Press **Refresh device list**, select the device again, and press **Apply**.
3. In **Volume** on the same page, check that the master volume and other volumes are not 0.

If the sound stops after you unplug and reconnect a device, pressing **Apply** may fix it.

### The sound crackles or cuts out

Increase **Buffer size** in Settings → **Audio**.

### The sound seems delayed

See [Timing and latency](06-timing.md).

## Input

### The keyboard or controller does not respond

- In Settings → **Input Devices**, check that your controller is shown as connected.
- In Settings → **Key Config**, check the bindings for the key mode you are playing (such as 7K). Each key mode has its own bindings.
- A warning icon next to a binding means the same key is also used by another action.

### My MIDI keyboard does not respond

- Check the MIDI input port and channel in **Input Devices**. If you unplugged the keyboard and plugged it back in, choose **Reconnect**.
- If you can play a chart but cannot select a song, check the [MIDI bindings](04-controls.md) for the 7K / 14K or 9K layout you use for song select.

### The turntable is hard to trigger or moves too far

Adjust **Analog scratch** and **Analog sensitivity** in Settings → **Input Devices**.

## Scores and IR

### Scores are not saved

Scores from autoplay, replay playback, practice, and plays with a converted key mode are not saved.
When an assist takes effect, only the ASSIST clear lamp is saved.

### Imported or earlier scores do not appear

Scores are saved separately for each combination of rule and LN mode.
Set **Rule** and **LN mode** in Settings → **Gameplay** back to the settings you used for those scores.

### Scores are not submitted to IR

- Check in Settings → **IR** that you are shown as logged in.
- Scores played while offline are submitted automatically once you are back online.
- To check scores that failed to send, see "IR send queue" in Settings → **IR**, and use "Resend" to send them again.

## Where logs and data are stored

Press **F1** to open the BMZ Menu, go to **General**, and check where each folder is under **Storage**.
Use **Open** to open a folder and **Copy path** to copy its location.
The package type and how it is updated are also shown there.

| Item | Contents |
| --- | --- |
| User data | Settings, scores, replays, and skins you added |
| Current profile | Settings and scores of the profile you are using |
| Replays | Replays of the profile you are using |
| Logs | Logs |
| Cache | Temporary files. They are recreated as needed if you delete them |
| Bundled resources | Files bundled with BMZ Player. They are overwritten by updates |

**Clear Cache** asks for confirmation, then deletes images and previews extracted from archives, the measured system BGM volume, and update files no longer in use.
Use it when the cache has grown large or when Select screen images or previews do not show correctly.
Deleted files are made again when needed. Settings, scores, replays, and songs are not deleted.
**Troubleshooting** opens this page in your browser.

Back up the user data folder to keep your settings and scores safe.
Quit BMZ Player before making a backup.

### Storage and updates on macOS

- **Storage**: User data is stored in `~/Library/Application Support/BMZ Player`, the cache in `~/Library/Caches/BMZ Player`, and logs in `~/Library/Logs/BMZ Player`. They stay when the app is replaced.
- **In-app updates**: In the version from GitHub Releases, press **Update** when an update is found. BMZ Player downloads and extracts the update and shows the progress. Then press **Update and restart**. BMZ Player closes, the app is replaced with the new version, and it starts again automatically. No BMZ Player window is shown while the app is replaced.

### Storage and updates on Linux

- **In-app updates for the tar.gz version**: If you extracted the tar.gz from GitHub Releases into a folder you can write to, press **Update** and then **Update and restart** when an update is found. BMZ Player closes, replaces the files in the extracted folder with the new version, and starts again. A separate window shows the progress while the files are replaced, and closes when BMZ Player is up again. Your user data, the `data` folder and files you added stay as they are. If another BMZ Player started from the same folder is running, close them all first. If the update fails, the previous version is restored and started, and it shows the reason. If the app cannot update itself, for example because the folder is not writable, update manually as described below.
- **tar.gz version**: User data is stored in `~/.local/share/bmz-player`. To update manually, extract the new tar.gz into another folder and start `./bmz-player` from it. Your data carries over as is. If you set the storage with `BMZ_DATA_DIR` or similar, specify the same absolute path for the new version. Before deleting the old folder, make sure no data or downloaded charts remain in it.
- **Portable tar.gz**: Create a `data` folder next to `./bmz-player` in the extracted folder to store your data there. Song folders and other locations are saved as absolute paths, so do not change where the `data` folder is. To update manually, rename the current folder, put the newly extracted folder at the original name and location, and then move the `data` folder into it. If you move it somewhere else, update the saved locations as described in "When you move your data" below.
- **When you move your data**: Song folders and the folders for downloaded charts are saved as absolute paths. If you move the `data` folder or copy data from another location, these records still point to the old place. Quit every BMZ Player window, then run `./bmz-player data rebase-paths OLD_DATA_FOLDER` in the new folder to list the locations that will be updated. Nothing is changed yet. After checking the list, run the same command again with `--apply` at the end. The files from before the change are kept in `backups` in the `data` folder.
- **Flatpak version**: If you installed the `.flatpak` from GitHub Releases, download the new `.flatpak` and reinstall it for the same installation (`--user` or `--system`), for example `flatpak install --user --reinstall ./file-name.flatpak`. `flatpak update` works only if you installed it from a remote that provides updates. Its data is in `~/.var/app/net.hyrorre.BMZPlayer` and is not shared with the tar.gz version. To remove the data as well, run `flatpak uninstall --delete-data net.hyrorre.BMZPlayer`.

## Report a problem

Report problems on [GitHub Issues](https://github.com/hyrorre/bmz-player/issues).
The following information helps us find the cause:

- Your OS and BMZ Player version
- What you did and what happened
- The log files in the Logs folder
- Screenshots if useful (press **F12** to save one)
