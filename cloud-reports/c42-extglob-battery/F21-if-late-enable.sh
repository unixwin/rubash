shopt -u extglob
if shopt -s extglob; then
    printf '%s\n' x?(ray)
fi
