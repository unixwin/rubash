x=b
{
  {
    case "$x" in
      [ab]*)
        ! false && {
          (
            (
              outer() {
                local x=$1
                inner() {
                  local v=$x
                  printf '<%s>\n' "31:$x:$v"
                  false
                }
                inner "$x" next && echo "yes:$x"
                echo "fn:$?:$x"
              }
              outer a b
              exit "$?"
            ) &
            wait "$!"
            echo "wait:$?"
          )
        } || echo "fallback:$?"
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  } 3>out 2>&1 >&3
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
