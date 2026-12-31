x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      read -r v
      case "$x$1" in
        [ab]*)
          v=$(
            (( n+=1 ))
            printf '%s\0' "27:$x:$i:$j" >&2
            (exit 3)
          )
          echo "sub:$?:$v"
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    cat out
    return "$?"
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
