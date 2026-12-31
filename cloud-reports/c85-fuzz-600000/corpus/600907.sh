x=ax
[[ -n $x ]] && {
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      {
        read -r v
        (
          (
            x+=z
            printf '%s ' "54:$x:$i:$j" >&2
            (exit 6)
            exit 3
          ) &
          wait
          echo "wait:$?"
        )
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
      return 3
    }
    inner b
    echo "fn:$?:$x"
  }
  outer bx
} || echo "fallback:$?"
