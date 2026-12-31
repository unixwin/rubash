x=by
v=$(
  outer() {
    local x=$1
    inner() {
      local v=$x
      for i in 1 2 3; do
        x+=a
        {
          read -r v
          printf '%s ' "93:$x:$v" >&2
          (exit 5)
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        cat out
        if (( i == 2 )); then continue; fi
      done
      return "$?"
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer "$x" b
)
echo "sub:$?:$v"
