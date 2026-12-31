x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    (
      set -m
      (
        for i in 1 2 3; do
          for j in a b; do
            if (( i == 2 )); then break 2; fi
            set -T
            trap 'echo "RETURN:$?:$x" >&2' RETURN
            (( n+=1 ))
            printf '%s ' "54:$x:$i:$j"
            (exit 6)
            trap - RETURN
            x+=a
          done
        done
        exit "$?"
      ) &
      wait %1
      echo "wait:$?"
    )
    return 3
  }
  ! inner b
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
