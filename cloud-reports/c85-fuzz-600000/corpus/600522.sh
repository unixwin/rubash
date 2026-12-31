x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    set -o pipefail
    {
      (
        (
          {
            read -r v
            x+=z
            printf '%s\0' "55:$x:$1:$#"
            echo "err:$x" >&2
          } 3>&1 >out 2>&3 <<<"in-$x"
          echo "fd:$?"
          cat out
        ) &
        wait
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return 0
  }
  ! inner b
  echo "fn:$?:$x"
}
outer ab "$x"
