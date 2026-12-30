// Command build builds the Go example into gw_wasm_go.wasm, with its manifest:
// copy that into a plugins folder (docs/plugins.md, "Sandboxed plugins"). Needs
// componentize-go 0.5 on the PATH (docs/plugins/languages.md, "Other languages").
//
//	go run ./cmd/build
package main

import (
	"fmt"
	"os"
	"os/exec"
)

const (
	// The app's contract, in the version this example's world (wit/world.wit)
	// names: a plugin loads in every app with that version or a later 0.3.
	contract  = "../../crates/gw-plugin-wasm/wit-released/0.3.0.wit"
	world     = "gausswerk:go-example/plugin"
	component = "gw_wasm_go.wasm"
)

func main() {
	if err := build(); err != nil {
		fmt.Fprintln(os.Stderr, "build:", err)
		os.Exit(1)
	}
	fmt.Println("built", component)
}

func build() error {
	// Next to the world, where componentize-go looks for it.
	wit, err := os.ReadFile(contract)
	if err != nil {
		return fmt.Errorf("run this in plugins/wasm-go: %w", err)
	}
	if err := os.MkdirAll("wit/deps", 0o755); err != nil {
		return err
	}
	if err := os.WriteFile("wit/deps/gausswerk.wit", wit, 0o644); err != nil {
		return err
	}
	// The bindings (wit_exports.go and the gausswerk_plugin_* packages), then the
	// component, then its manifest.
	if err := run("componentize-go", "-d", "wit", "-w", world, "bindings"); err != nil {
		return err
	}
	if err := run("componentize-go", "-d", "wit", "-w", world, "build", "-o", component); err != nil {
		return err
	}
	return run("go", "run", "./cmd/add-manifest", component, "gausswerk.json")
}

func run(name string, args ...string) error {
	cmd := exec.Command(name, args...)
	// Without the builder's folders, which panic traces would name.
	cmd.Env = append(os.Environ(), "GOFLAGS=-trimpath")
	cmd.Stdout = os.Stdout
	cmd.Stderr = os.Stderr
	if err := cmd.Run(); err != nil {
		return fmt.Errorf("%s: %w", name, err)
	}
	return nil
}
