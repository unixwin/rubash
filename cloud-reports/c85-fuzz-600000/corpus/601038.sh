x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x$1" in
      a|b?)
        (
          (
            {
              read -r v
              i=0
              while (( i < 2 )); do
                (( ++i ))
                for j in a b; do
                  :
                  x+=z
                  printf '%s\n' "41:$x:$i:$j" >&2
                  (exit 1)
                  if (( i > 1 )); then break 2; fi
                done
              done
            } >out 2>&1 <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          ) &
          wait
          echo "wait:$?"
        )
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner b
  echo "fn:$?:$x"
}
outer bx
