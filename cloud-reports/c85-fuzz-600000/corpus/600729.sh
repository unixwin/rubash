x=a
case "$x" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local x=$1
        [[ -n $x ]] && {
          {
            read -r v
            set -T
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            i=0
            while (( i < 3 )); do
              (( ++i ))
              printf '<%s>\n' "33:$x:$i:$j" >&2
              echo "err:$x" >&2
              if (( i > 1 )); then break; fi
              echo "iter:$?:$i"
            done
            trap - DEBUG
          } 3>out 2>&1 >&3 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        } || echo "fallback:$?"
        return 3
      }
      inner a "$x"
      echo "fn:$?:$x"
    }
    outer bx
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
