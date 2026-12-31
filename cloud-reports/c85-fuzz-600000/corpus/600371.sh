x=ab
for i in 1 2 3; do
  for j in a b; do
    :
    case "$x" in
      a*)
        {
          trap 'echo "EXIT:$?:$x"' EXIT
          (( n+=1 ))
          printf '%s\0' "51:$x:$v"
          (exit 3)
        } &>out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    if [[ $x = b* ]]; then break 2; fi
  done
done
echo "end:$?:$x"
