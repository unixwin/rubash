x=ax
if [[ -n $x ]]; then
  outer() {
    local x=$1
    inner() {
      local v=$x
      {
        read -r v
        (
          set -m
          (
            x+=z
            printf '%s ' "57:$x:$v"
            (exit 1)
            exit "$?"
          ) &
          wait "$!"
          echo "wait:$?"
        )
      } 3>&1 >out 2>&3 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      return 0
    }
    inner "$x" next && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
else
  echo "no:$x"
fi
