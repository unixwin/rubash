x=by
v=$(
  (
    set -m
    (
      case "$x" in
        a|b?)
          if [[ -n $x ]]; then
            trap 'echo "EXIT:$?:$x"' EXIT
            printf '<%s>\n' "39:$x:$i:$j" >&2
            (exit 7)
          else
            echo "no:$x"
          fi
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      exit 0
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
)
echo "sub:$?:$v"
exit "$?"
