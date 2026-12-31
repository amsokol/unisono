package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"go/ast"
	"go/constant"
	"go/parser"
	"go/token"
	"go/types"
	"io"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
)

// A package as Go tells of it, `go help list`.
type goPackage struct {
	ImportPath, Name, Dir, ForTest     string
	GoFiles, CgoFiles                  []string
	Imports, TestImports, XTestImports []string

	part *part
	// What it declares, once it has been read.
	types *types.Package
}

// The package of the framework that the code of every contract takes, and nobody has to take otherwise.
const ofContracts = "github.com/amsokol/unisono/library/go/unisono/contract"

// Asks Go for the packages, and gives those that can have to do with a contract, by their names.
//
// It sees what is built on this system.
func readPackages() ([]*part, error) {
	// All of the modules that are worked on, and whatever they and their tests take.
	command := exec.Command("go", "list", "-deps", "-test",
		"-json=ImportPath,Name,Dir,ForTest,GoFiles,CgoFiles,Imports,TestImports,XTestImports", "work")
	var wrong bytes.Buffer
	command.Stderr = &wrong
	written, err := command.Output()
	if err != nil {
		return nil, fmt.Errorf("go list: %w\n%s", err, wrong.Bytes())
	}
	root, err := filepath.Abs(".")
	if err != nil {
		return nil, err
	}
	byPath := map[string]*goPackage{}
	for told := json.NewDecoder(bytes.NewReader(written)); ; {
		one := &goPackage{}
		if err := told.Decode(one); errors.Is(err, io.EOF) {
			break
		} else if err != nil {
			return nil, fmt.Errorf("go list: %w", err)
		}
		// The same once more, for a test, and the program that Go makes of the tests, whose file lies elsewhere.
		if one.ForTest != "" || slices.ContainsFunc(one.GoFiles, filepath.IsAbs) {
			continue
		}
		one.part = &part{
			name: one.ImportPath, place: within(root, one.Dir), isProgram: one.Name == "main", logic: map[string]string{},
		}
		byPath[one.ImportPath] = one
	}
	takenBy := map[*goPackage][]*goPackage{}
	for _, one := range byPath {
		for number, path := range slices.Concat(one.Imports, one.TestImports, one.XTestImports) {
			// What the tests of others take, Go does not tell.
			if other := byPath[path]; other != nil {
				one.part.takes = append(one.part.takes, taken{other.part, number < len(one.Imports)})
				takenBy[other] = append(takenBy[other], one)
			}
		}
	}
	var parts []*part
	read := &reader{packages: map[string]*goPackage{}, files: token.NewFileSet(), written: map[string]bool{}}
	if framework := byPath[ofContracts]; framework != nil {
		for _, one := range whoKnow([]*goPackage{framework}, takenBy) {
			read.packages[one.ImportPath] = one
			parts = append(parts, one.part)
		}
	}
	slices.SortFunc(parts, func(one, other *part) int { return strings.Compare(one.name, other.name) })
	return parts, read.all(root)
}

// Reads what packages declare. Of all others it knows nothing: a method of a contract is told by the
// messages that it takes and gives, and those are in the contract.
type reader struct {
	packages map[string]*goPackage
	files    *token.FileSet
	// Whether a program has written the file.
	written map[string]bool
	wrong   error
}

// A service of a contract, with what connect-go has written for whoever carries it out.
type service struct {
	name    string
	handler *types.Interface
}

// Finds the contracts and the logic.
func (r *reader) all(root string) error {
	var services []service
	for path, one := range r.packages {
		if _, err := r.Import(path); err != nil {
			return err
		}
		for _, found := range servicesOf(one.types.Scope()) {
			one.part.contracts = append(one.part.contracts, found.name)
			services = append(services, found)
		}
	}
	for _, one := range r.packages {
		scope := one.types.Scope()
		for _, name := range scope.Names() {
			declared, isType := scope.Lookup(name).(*types.TypeName)
			if !isType || declared.IsAlias() {
				continue
			}
			file := r.files.PositionFor(declared.Pos(), false).Filename
			// What connect-go writes beside the contract carries it out too, and so does a mock.
			if r.written[file] {
				continue
			}
			for _, service := range services {
				if carriesOut(declared.Type(), service.handler) {
					one.part.logic[service.name] = within(root, file)
				}
			}
		}
	}
	return r.wrong
}

// Import reads a package for whoever takes it. The compiler says what is wrong with it, not we.
func (r *reader) Import(path string) (*types.Package, error) {
	one := r.packages[path]
	if one == nil {
		return nil, errors.New("it has nothing to do with a contract")
	}
	if one.types != nil {
		return one.types, nil
	}
	var parsed []*ast.File
	for _, name := range slices.Concat(one.GoFiles, one.CgoFiles) {
		file := filepath.Join(one.Dir, name)
		holds, err := parser.ParseFile(r.files, file, nil, parser.ParseComments|parser.SkipObjectResolution)
		if err != nil {
			r.wrong = errors.Join(r.wrong, err)
			continue
		}
		r.written[file] = ast.IsGenerated(holds)
		parsed = append(parsed, holds)
	}
	config := types.Config{Importer: r, IgnoreFuncBodies: true, Error: func(error) {}}
	one.types, _ = config.Check(path, r.files, parsed, nil)
	return one.types, nil
}

// The services that stand in a contract: each has the constant `LoansServiceName` with its whole name,
// and the interface `LoansServiceHandler`.
func servicesOf(scope *types.Scope) (found []service) {
	for _, name := range scope.Names() {
		short, isName := strings.CutSuffix(name, "Name")
		said, isConstant := scope.Lookup(name).(*types.Const)
		if !isName || !isConstant || said.Val().Kind() != constant.String {
			continue
		}
		whole := constant.StringVal(said.Val())
		declared, isType := scope.Lookup(short + "Handler").(*types.TypeName)
		if !isType || !strings.HasSuffix(whole, "."+short) {
			continue
		}
		// Without a method everything would carry it out.
		if handler, isInterface := declared.Type().Underlying().(*types.Interface); isInterface && handler.NumMethods() > 0 {
			found = append(found, service{whole, handler})
		}
	}
	return found
}

// Whether a type has the logic of a service.
func carriesOut(one types.Type, service *types.Interface) bool {
	// One by one, because of what is inside and comes from a package that was not read the compiler
	// would believe that it has every method.
	has := types.NewMethodSet(types.NewPointer(one))
	for method := range service.Methods() {
		found := has.Lookup(method.Pkg(), method.Name())
		if found == nil || !types.Identical(found.Type(), method.Type()) {
			return false
		}
		// What comes from an interface inside is handed on to another one, as by a client that remembers
		// what it was told.
		if of, isMethod := found.Obj().(*types.Func); !isMethod || types.IsInterface(of.Signature().Recv().Type()) {
			return false
		}
	}
	return true
}
