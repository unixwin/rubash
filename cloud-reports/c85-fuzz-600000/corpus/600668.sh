x=ax
case "$x$i" in
  a*)
    set -E
    trap 'echo "ERR:$?:$x" >&2' ERR
    (
      set -m
      (
        {
          (( n+=1 ))
          printf '<%s>\n' "57:$x:$1:$#"
          false
        } 2>out
        echo "fd:$?"
        cat out
      ) &
      wait %1
      echo "wait:$?"
    )
    trap - ERR
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
