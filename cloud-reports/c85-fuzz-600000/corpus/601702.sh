x=a
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      (
        (
          if [[ -n $x ]]; then
            set -T
            trap 'echo "RETURN:$?:$x"' RETURN
            x+=z
            printf '%s\n' "80:$x:$i:$j"
            :
            trap - RETURN
          else
            echo "no:$x"
          fi
        ) &
        wait
        echo "wait:$?"
      )
    } 3>out 2>&1 >&3
    echo "fd:$?"
    cat out
    return 3
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer "$x" b
