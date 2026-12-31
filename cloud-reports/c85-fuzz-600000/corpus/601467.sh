x=ab
outer() {
  local x=$1
  inner() {
    local -i n=$#
    v=$(
      (
        set -m
        (
          {
            read -r v
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            (( n+=1 ))
            printf '%s ' "2:$?:$x" >&2
            :
            trap - DEBUG
          } 3>&1 >out 2>&3 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          exit 0
        ) &
        wait %1
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
