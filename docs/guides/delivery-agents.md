# Where submissions come from

Thot reads submissions from a folder of your computer or from Google Drive. It never changes the originals.

| | Your computer | Google Drive |
| --- | --- | --- |
| Configuration | None | One file and access to your account |
| Files in subfolders | Yes | No, only files directly in the folder |
| A folder as one submission | Yes | No |
| State | Tested | Experimental: expired access and interrupted downloads have not been tested |

## Files on your computer

Put them in `instances/<class>/deliveries/`. Any structure works:

```text
deliveries/
├── ana_divide.sh
├── bo/divide.sh
└── group A/eva example/divide.sh
```

Then prepare the class:

```sh
thot instance prepare --instance autumn
thot instance review --instance autumn
```

Thot looks for the ID, the name or the email of each student in the names of the files and folders. If a file could belong to nobody or to several students, Thot does not guess: it lists the file for you to decide.

### When the student submits a folder

Declare the delivery with `kind: directory` in the assessment. Each folder directly inside `deliveries/` is then one submission. Links and special files are refused.

## Files on Google Drive

### Google Drive professor setup

**1. Get an OAuth client.** This identifies Thot to Google. Ask the person who maintains Thot for it, or [create one](google-drive-developer.md). It has two values. Set them in the terminal that you use for Thot:

```sh
export THOT_GDRIVE_CLIENT_ID='...'
export THOT_GDRIVE_CLIENT_SECRET='...'
```

**2. Write the address of the folder** in `sources.yaml`, beside `project.yaml`. For a different folder in each class, put the file in `instances/<class>/` instead:

```yaml
schema_version: thot.sources/v1
sources:
  submissions:
    kind: gdrive
    folder_url: https://drive.google.com/drive/folders/REPLACE_WITH_FOLDER_ID
    extensions: [.sh]
```

`extensions` limits the files that Thot assigns by itself.

**3. Prepare the class** and give permission in the browser:

```sh
thot instance prepare --instance autumn
```

Thot prints an address. Open it on the same computer, choose the account that can see the folder, and accept within five minutes.

- **Google may warn that the application is not verified.** Continue only if you know who gave you the client.
- **Thot can read every file that your account can see**, not only that folder. It cannot change anything.
- The permission is saved in `~/.config/thot/google-drive-token.json`, which only you can read. It is never copied to the project or to a VM. Do not share it.
- With a client in test mode, the permission lasts seven days. `thot run` asks for it again before it starts.

### Thot on another computer

If you use Thot through SSH, the browser is on a different computer. Thot prints a command like this one. Run it in another terminal of the computer with the browser, and keep it open until you have finished:

```sh
ssh -N -L 127.0.0.1:PORT:127.0.0.1:PORT USER@REMOTE_HOST
```

`PORT` is the number that Thot shows. Then open the address in the browser.

### Look at the files

```sh
thot deliveries list submissions
thot deliveries get submissions FILE_ID ./copy.sh
```

`list` shows the name and the ID of each file. `get` downloads one, and does not replace an existing file. In a project with several classes, write the project and the class before the source: `thot deliveries list . autumn submissions`.

### Limits

- Google documents, shortcuts and shared drives are not supported.
- If a download is interrupted, it starts again from the beginning.

## Correct the assignments

| Problem | Command |
| --- | --- |
| A file without a student | `thot instance assign --instance autumn --student eva --delivery script --file work.sh` |
| Two files with the same name, or a file on Drive | Use `--source ID --locator LOCATOR` instead of `--file`. `thot instance show` lists both values |
| A wrong value in the list | Correct `students.csv`, or use `thot instance set --instance autumn --student eva --property KEY --value VALUE` |

The corrections are saved in `overrides.yaml` and used every time Thot prepares the class. Do not edit `instance.yaml`: Thot stops if it finds changes in it.

**If the students give you a link,** put it in a column of `students.csv` and write `reference_column: <header>` in the source. Thot then uses that link instead of the file name. If the link does not match a file, Thot does not look for another one.

`thot instance prepare` can still print a student as missing although you have assigned the file. `thot instance review` shows the real state.

## Size

Each submission can have 128 MiB and 10,000 files. For larger ones, raise the limits in the assessment or in `project.yaml`:

```yaml
settings:
  delivery: {max_bytes: 21474836480}   # 20 GiB
```

The disk of the VM is a separate setting, `platform.resources.disk_gib`.

## During a run

Each student's files are copied when their turn comes. The copy is checked with SHA-256, and stays in the run until `delivery/release` or `thot cleanup`. The results keep the name, size, date and SHA-256 of the file.

Thot distinguishes a student who submitted nothing from a file that could not be read. Neither gives a zero by itself.
