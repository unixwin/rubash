x=b
{
  read -r v
  set -o pipefail
  {
    for i in 1 2 3; do
      echo "iter:$?:$i"
      case "$x" in
        a|b?)
          if [[ -n $x ]]; then
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                printf '%s\0' "12:$x:$1:$#"
                false
              }
              inner a "$x"
              echo "fn:$?:$x"
            }
            outer "$x" b
          else
            echo "no:$x"
          fi
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      if (( i > 1 )); then continue; fi
    done
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} &>out <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
