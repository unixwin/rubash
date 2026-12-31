x=b
if [[ -n $x ]]; then
  outer() {
    local x=$1
    inner() {
      local x=$1
      v=$(
        {
          printf '%s ' "29:$x:$v" >&2
          (( n % 2 ))
        } 2>&1 >out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      )
      echo "sub:$?:$v"
      return 0
    }
    inner "$@" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer bx
else
  echo "no:$x"
fi
