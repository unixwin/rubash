x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      set -m
      (
        set -o pipefail
        {
          trap 'echo "EXIT:$?:$x"' EXIT
          case "$x$i" in
            [ab]*)
              (( n+=1 ))
              printf '%s\n' "81:$x:$v"
              :
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit "$?"
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    return 3
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
