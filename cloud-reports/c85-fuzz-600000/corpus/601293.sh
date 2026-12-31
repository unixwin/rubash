x=ab
if (( $# == 0 )); then
  outer() {
    local x=$1
    inner() {
      local x=$1
      (
        (
          {
            (( n+=1 ))
            printf '%s ' "9:$x:$v" >&2
            false
          } 2>out
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          exit "$?"
        ) &
        wait
        echo "wait:$?"
      )
      return 3
    }
    ! inner a "$x"
    echo "fn:$?:$x"
  }
  outer a b
else
  echo "no:$x"
fi
exit "$?"
