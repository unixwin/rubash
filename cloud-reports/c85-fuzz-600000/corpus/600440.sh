x=a
{
  set -E
  trap 'echo "ERR:$?:$x" >&2' ERR
  case "$x" in
    a*|b*)
      v=$(
        if ! false; then
          (( n+=1 ))
          printf '%s\0' "75:$x:$v"
          false
        else
          echo "no:$x"
        fi
      )
      echo "sub:$?:$v"
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
  trap - ERR
} &>out
echo "fd:$?"
cat out
exit "$?"
