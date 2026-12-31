x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      read -r v
      (
        set -m
        (
          case "$x$1" in
            a|b?)
              trap 'echo "RETURN:$?:$x" >&2' RETURN
              x+=z
              printf '%s\n' "89:$x:$i:$j"
              false
              trap - RETURN
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          exit "$?"
        ) &
        wait -f %+
        echo "wait:$?"
      )
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
