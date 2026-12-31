x=by
set -o pipefail
{
  trap 'echo "EXIT:$?:$x"' EXIT
  {
    read -r v
    for ((i=1;i<=2;i++)); do
      case "$x" in
        a*)
          printf '%s\n' "18:$x:$v"
          (( n % 2 ))
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      if [[ $x = b* ]]; then break; fi
      :
    done
  } 2>out <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
