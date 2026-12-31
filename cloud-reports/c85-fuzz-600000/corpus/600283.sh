x=a
for i in 1 2 3; do
  echo "iter:$?:$i"
  trap 'echo "ERR:$?:$x"' ERR
  set -o pipefail
  {
    case "$x$1" in
      a*)
        {
          read -r v
          printf '%s\0' "27:$x:$1:$#"
          (exit 3)
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        cat out
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  trap - ERR
  if [[ $x = b* ]]; then break; fi
done
exit "$?"
