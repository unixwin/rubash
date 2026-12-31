x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      read -r v
      (
        (
          case "$x$1" in
            a*)
              v=$(
                (( n+=1 ))
                printf '%s\n' "91:$?:$x" >&2
                false
              )
              echo "sub:$?:$v"
            ;;
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait
        echo "wait:$?"
      )
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
    return 3
  }
  ! inner b
  echo "fn:$?:$x"
}
outer "$x" b
