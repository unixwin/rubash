x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    if [[ -n $x ]]; then
      (
        set -m
        (
          (( n+=1 ))
          printf '%s\n' "91:$x:$v"
          false
          exit 0
        ) &
        wait "$!"
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer a b
echo "end:$?:$x"
