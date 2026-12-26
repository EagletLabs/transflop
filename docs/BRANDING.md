# Deployment branding

One image supports different installations. Without `TRANSFER_BRANDING_DIR`, Transflop uses its own name,
blue Harbour theme, bundled fonts and icons. There is no logo banner, app menu or external shortcut.

Copy [the example](../examples/branding/branding.json) to a directory outside the source tree as
`branding.json`. All fields are optional. A minimal file is `{"name":"Cloudpost"}`.
To try the full example locally after building the image, run

```sh
docker run --rm -p 127.0.0.1:8080:8080 -e TRANSFER_DEV_USER=sam:admin \
  -v "$PWD/examples/branding:/run/branding:ro" \
  -e TRANSFER_BRANDING_DIR=/run/branding transflop
```

For production, add only the read-only mount and `TRANSFER_BRANDING_DIR` to your existing deployment.
Keep your OIDC, storage and key mounts separate. You can start with an empty directory.
Install assets first, then atomically replace `branding.json`. On requests the server checks the
directory at most every two seconds. Refresh the browser to see the change. Invalid live updates
leave the last good package in memory. An invalid package at startup stops the server.
Empty the directory or supply `{}` to restore the public theme picker and the user's saved choice.
A non-default package selects a fixed light theme for all visitors.

**Anyone who can reach the site can read its branding before sign-in**, including menu destinations,
images and font data. Only use assets you can distribute to that audience. Keep secrets out of the
package. The server serves a snapshot at `/branding.json` and the icon at `/favicon.ico`. The package
directory itself is never mounted as the web root.

| Field | Effect |
| --- | --- |
| `name` | Product name in the page, browser title, sign-in errors, emails and untitled archives. Use 1–40 filename-safe characters. The SMTP sender is configured separately with `TRANSFER_MAIL_FROM`. |
| `accent`, `hover`, `bar_hover` | Hex colors in `#RRGGBB` for the navigation bar and primary actions, primary action hover and navigation hover. Choose colors legible behind white text. |
| `colors` | Optional object of `#RRGGBB` overrides. For example, `{"panel":"#122444","deep":"#122444","sky":"#2244aa","ground":"#f6f7fa"}` sets the form header, headings, action color and background. See [ColorRole](../crates/shared/src/branding.rs) for all keys, written in snake_case. |
| `logo` | PNG above the bar on larger screens, scaled to fit 424 × 92. |
| `font`, `favicon` | A TTF or OTF display font and an ICO browser icon. |
| `home`, `home_icon` | Home button label and PNG. |
| `menu_label`, `menu_icon` | App launcher label and PNG. The launcher appears only with menu items. |
| `menu`, `shortcuts` | Up to 12 items in a three-column menu and up to two direct links in the bar. Shortcuts disappear first on smaller screens. |
| `signed_in_as` | Settings text in each supplied language with exactly one `%%` placeholder for the account name. |

Labels require `en` and `nl`. Optional `de`, `fr` and `es` fall back to English. Each link has a `label`, an absolute HTTPS `url` without credentials,
an optional PNG `icon` and an optional boolean `invert` for reversing light and dark icons. For example

```json
{"label":{"en":"News","nl":"Nieuws"},"url":"https://news.example.org/","icon":"news.png","invert":true}
```

Place assets beside the manifest. Use plain filenames with ASCII letters, numbers, dots, underscores or
hyphens and lowercase extensions. The manifest is limited to 64 KiB, PNG and ICO files to 256 KiB each,
PNGs to 2048 × 2048 and the font to 2 MiB. For small packages a Kubernetes ConfigMap can hold the folder.
Mount the entire volume read-only. A `subPath` mount will miss updates.

## GitOps

Include this fragment in the Deployment's pod spec, preserving its other settings.

```yaml
containers:
  - name: transflop
    env:
      - name: TRANSFER_BRANDING_DIR
        value: /run/branding
    volumeMounts:
      - name: branding
        mountPath: /run/branding
        readOnly: true
volumes:
  - name: branding
    configMap:
      name: transflop-branding
      optional: true
```

Generate the ConfigMap in the same namespace from a private Kustomize overlay.

```yaml
configMapGenerator:
  - name: transflop-branding
    options:
      disableNameSuffixHash: true
    files:
      - branding.json
      - logo.png
```

List every referenced asset. Keep the name stable and exclude this ConfigMap from automatic
rollout triggers. Allow time for Kubernetes to project the files. Check `/branding.json` for the
new name and `custom` flag. Revert the overlay commit to restore a previous package.
