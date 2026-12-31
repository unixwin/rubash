shopt -s extglob
for v in pkg/a/xx pkg/a/b/x doc/1/x doc/12/x pkg/.a/x
do
    case $v in
        @(pkg/*|doc/?)/+(x)) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
