x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      read -r v
      (
        set -m
        (
          printf '%s ' "64:$x:$i:$j" >&2
          false
        ) &
        wait -f %+
        echo "wait:$?"
      )
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer a b
