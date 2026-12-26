# Deployment branding

One image supports different installations. Without `TRANSFER_BRANDING_DIR`, Transflop uses its own name,
teal accent, bundled fonts and icons. There is no logo banner, app menu or external shortcut.

Copy [the example](../examples/branding/branding.json) to a directory outside the source tree as
`branding.json`. All fields are optional. A minimal file is `{"name":"Cloudpost"}`.
To try the full example locally after building the image, run

```sh
docker run --rm -p 127.0.0.1:8080:8080 -e TRANSFER_DEV_USER=sam:admin \
  -v "$PWD/examples/branding:/run/branding:ro" \
  -e TRANSFER_BRANDING_DIR=/run/branding transflop
```

For production, add only the read-only mount and `TRANSFER_BRANDING_DIR` to your existing deployment.
Keep your OIDC, storage and key mounts separate. Restart after changing the package. Startup fails if
the manifest or a referenced file cannot be loaded. Remove the variable and restart to restore defaults.

**Anyone who can reach the site can read its branding before sign-in**, including menu destinations,
images and font data. Only use assets you can distribute to that audience. Keep secrets out of the
package. The server serves a snapshot at `/branding.json` and the icon at `/favicon.ico`. The package
directory itself is never mounted as the web root.

| Field | Effect |
| --- | --- |
| `name` | Product name in the page, browser title, sign-in errors, emails and untitled archives. Use 1–40 filename-safe characters. The SMTP sender is configured separately with `TRANSFER_MAIL_FROM`. |
| `accent`, `hover`, `bar_hover` | Hex colors in `#RRGGBB` for the navigation bar and primary actions, primary action hover and navigation hover. Choose colors legible behind white text. |
| `logo` | PNG above the bar on larger screens, scaled to fit 424 × 92. |
| `font`, `favicon` | A TTF or OTF display font and an ICO browser icon. |
| `home`, `home_icon` | Home button label and PNG. |
| `menu_label`, `menu_icon` | App launcher label and PNG. The launcher appears only with menu items. |
| `menu`, `shortcuts` | Up to 12 items in a three-column menu and up to two direct links in the bar. Shortcuts disappear first on smaller screens. |
| `signed_in_as` | Settings text in both languages with exactly one `%%` placeholder for the account name. |

Labels have both `en` and `nl` strings. Each link has a `label`, an absolute HTTPS `url` without credentials,
an optional PNG `icon` and an optional boolean `invert` for reversing light and dark icons. For example

```json
{"label":{"en":"News","nl":"Nieuws"},"url":"https://news.example.org/","icon":"news.png","invert":true}
```

Place assets beside the manifest. Use plain filenames with ASCII letters, numbers, dots, underscores or
hyphens and lowercase extensions. The manifest is limited to 64 KiB, PNG and ICO files to 256 KiB each,
PNGs to 2048 × 2048 and the font to 2 MiB. For small packages a Kubernetes ConfigMap can hold the folder.
Mount the entire volume read-only and restart the deployment when it changes.
