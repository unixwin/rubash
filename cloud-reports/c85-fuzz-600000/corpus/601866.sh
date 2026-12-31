x=a
{
  {
    read -r v
    for ((i=1;i<=3;i++)); do
      if (( i == 2 )); then continue; fi
      case "$x$1" in
        a*)
          set -T
          trap 'echo "RETURN:$?:$x"' RETURN
          outer() {
            local x=$1
            inner() {
              local v=$x
              printf '%s\0' "89:$x:$1:$#" >&2
              (( n % 2 ))
              return 0
            }
            inner a "$x" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer a b
          trap - RETURN
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      echo "iter:$?:$i"
    done
  } >out 2>&1 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
