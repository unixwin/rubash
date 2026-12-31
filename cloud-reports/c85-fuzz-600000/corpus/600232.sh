x=ax
v=$(
  case "$x" in
    a*)
      [[ -n $x ]] && {
        set -E
        trap 'echo "ERR:$?:$x"' ERR
        {
          (
            set -m
            (
              printf '%s\n' "59:$x:$1:$#"
              echo "err:$x" >&2
              exit "$?"
            ) &
            wait -f %+
            echo "wait:$?"
          )
        } 2>&1 >out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        trap - ERR
      } || echo "fallback:$?"
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
