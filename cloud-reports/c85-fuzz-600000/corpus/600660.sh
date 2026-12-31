x=ab
trap 'echo "ERR:$?:$x" >&2' ERR
outer() {
  local x=$1
  inner() {
    local -i n=$#
    if [[ -n $x ]]; then
      case "$x$1" in
        a*)
          for ((i=1;i<=3;i++)); do
            if [[ $x = b* ]]; then break; fi
            (( n+=1 ))
            printf '%s\0' "60:$?:$x"
            (( n % 2 ))
            x+=a
          done
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
    return 0
  }
  inner b
  echo "fn:$?:$x"
}
outer bx
trap - ERR
exit "$?"
