football-notes {version} for Windows 10 and 11 (64-bit)
====================================================

Draw on football broadcast frames and clips in the camera's perspective.

Start
-----
Double-click football-notes-gui.exe.

The first time, Windows may say "Windows protected your PC", because this
free app isn't signed by a company. Click "More info", then "Run anyway".

The first time, the app offers to download its AI models (766 MB, once).
Click Download. Pictures, drawing and saving work while they download, or
without them; Find the camera and Find players need them. They go in a
"models" folder here, and each file is checked before it is used. From the
command line: football-notes.exe models --download

You can move the whole football-notes folder anywhere, for example to
Documents, and pin football-notes-gui.exe to the taskbar or Start. When
updating, keep the "models" folder.

Videos (optional)
-----------------
Pictures work straight away. To open videos, the app uses the free tool
ffmpeg. Open PowerShell (search for it in the Start menu) and run:

    winget install --id Gyan.FFmpeg -e

Then start football-notes again.

First picture
-------------
1. Open... a frame (PNG or JPEG) or a video, or drop one on the window.
2. Find the camera (right panel). Drawings now sit on the grass.
3. Find players. Everyone is outlined and sorted into teams.
4. Draw: R ring, A run, P pass, T label. Press ? for every shortcut.
5. Ctrl+S saves the project (the Save button, top left; a dot after the
   name means unsaved changes). Export... (top right) writes a picture,
   or with a gallery open, the picture or the whole gallery.

What's in this folder
---------------------
football-notes-gui.exe   the app
football-notes.exe       command line, MCP and HTTP API (optional)
DirectML.dll             runs the AI models on your graphics card
models\                  the AI models, once downloaded

Help, source code and updates:
https://github.com/randomcrit2020/football-notes

football-notes is free software under the GNU AGPL v3 or later (LICENSE.txt).
The models and libraries it uses keep their own licences
(THIRD-PARTY-NOTICES.txt).