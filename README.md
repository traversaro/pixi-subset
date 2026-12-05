# pixi-subset

Install and use only the packages you choose from a Pixi workspace.

## Install

```sh
cargo install --path . --locked
```

## Use

```sh
pixi subset exclude --all
pixi subset include planner perception
pixi subset install
pixi subset run my-task
```

Dependencies of the packages you select are installed automatically. Your
selection is stored locally in `.pixi/subset.toml`. `pixi subset reset` restores the
workspace default.

## Workspace default

Optionally, set the default selection in `pixi.toml`:

```toml
[tool.pixi-subset]
default = ["planner", "perception"]
```

Without one, all declared packages are selected.

Pixi 0.86 can report success without installing packages you just added. If that
happens, run `pixi clean -e <env>` and `pixi subset install` again.

## License

Copyright (c) 2026 Generative Bionics S.R.L. BSD-3-Clause.
