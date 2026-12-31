shopt -s extglob
for v in root root: root:a:b root:ab root:8
do
    case $v in
        root*(:[a-z])) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
