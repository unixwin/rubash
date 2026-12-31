x=ab
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      (
        {
          read -r v
          {
            x+=z
            printf '%s ' "32:$x"
            echo "err:$x" >&2
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } &>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      ) &
      wait
      echo "wait:$?"
    )
    return "$?"
  }
  ! inner b
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
