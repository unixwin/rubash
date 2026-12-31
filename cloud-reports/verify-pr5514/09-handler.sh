shopt -s extdebug
handler() {
    if [[ $BASH_COMMAND == 'v=changed' ]]; then
        echo hit
        return 2
    fi
    return 0
}
trap handler DEBUG
v=initial
f() { v=changed; v=tail; }
f
echo f=$? v=$v
