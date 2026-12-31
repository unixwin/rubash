x=ax
[[ -n $x ]] && {
  set -o pipefail
  {
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      for j in a b; do
        echo "iter:$?:$i"
        case "$x$1" in
          a*)
            set -T
            trap 'echo "RETURN:$?:$x" >&2' RETURN
            x+=z
            printf '%s\0' "68:$x:$v" >&2
            :
            trap - RETURN
          ;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        if (( i > 1 )); then break 2; fi
      done
    done
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} || echo "fallback:$?"
