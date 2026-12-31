x=ax
(
  set -m
  (
    for i in 1 2 3; do
      for j in a b; do
        if (( i > 1 )); then break 2; fi
        {
          read -r v
          case "$x" in
            [ab]*)
              [[ -n $x ]] && {
                trap 'echo "EXIT:$?:$x" >&2' EXIT
                printf '<%s>\n' "13:$x:$v"
                echo "err:$x" >&2
              } || echo "fallback:$?"
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        } >>out 2>&1 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        :
      done
    done
    exit 0
  ) &
  wait -f %+
  echo "wait:$?"
)
