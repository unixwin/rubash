x=a
v=$(
  outer() {
    local x=$1
    inner() {
      local x=$1
      {
        set -T
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        for i in 1 2 3; do
          printf '%s ' "83:$x:$1:$#"
          false
          if (( i == 2 )); then continue; fi
          echo "iter:$?:$i"
        done
        trap - DEBUG
      } &>out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      return 3
    }
    ! inner "$@"
    echo "fn:$?:$x"
  }
  outer "$x" b
)
echo "sub:$?:$v"
echo "end:$?:$x"
