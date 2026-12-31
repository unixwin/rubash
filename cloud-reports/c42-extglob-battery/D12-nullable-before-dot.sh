shopt -s extglob
: >.toml >cfg.toml >rc.toml
set -- ?(cfg).toml
printf '%s\n' "$#"
printf '<%s>\n' "$@"
