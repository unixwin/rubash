# Classify a fixed artifact list with an ordered set of component rules.
# Each stdin line requests one pass. Its contents are ignored.
set --
for component in \
    app audio backup batch bridge build cache catalog \
    charts client cloud codec config console convert core \
    data desktop docs draw editor engine export files \
    filter fonts forms format gallery graph grid help \
    icons image import index input jobs labels layout \
    lint list logs map media menu metrics model \
    notes output pack parse photos plot preview print \
    queue reader render reports search server shell sort \
    storage tables tasks templates text themes tools translate \
    tree ui upload video viewer widgets worker writer
do
    set -- "$@" "^($component)-v([0-9]+[.][0-9]+[.][0-9]+)-(linux|windows|darwin)-(amd64|arm64)[.]zip$"
done

while IFS= read -r request; do
    result=
    for artifact in \
        app-v1.0.0-linux-amd64.zip \
        layout-v3.5.1-darwin-arm64.zip \
        worker-v2.0.1-windows-amd64.zip \
        writer-v2.0.2-linux-arm64.zip \
        writer-latest-linux-arm64.zip \
        extras-v1.0.0-darwin-arm64.zip
    do
        for rule do
            if [[ $artifact =~ $rule ]]; then
                break
            fi
        done
        result+="${BASH_REMATCH[1]:-other}@${BASH_REMATCH[2]:-none}|"
    done
    printf '%s\n' "$result"
done
