import type { OpenCodeProject } from '@opencodex/contracts';
import { api } from '../../lib/api';
import { InstructionsDialog } from '../instructions/instructions-dialog';
import { projectName } from './project-metadata';

/** Edits a project's own instructions, which the gateway sends with every chat in it. */
export function ProjectInstructionsDialog({
  project,
  onClose,
}: {
  project: OpenCodeProject;
  onClose: () => void;
}) {
  return (
    <InstructionsDialog
      title={`${projectName(project)} instructions`}
      label="Project instructions"
      description="Sent with every chat in this project, on desktop and iPhone. They're saved on this computer, not in the repo; for instructions your team shares, use the repo's AGENTS.md."
      queryKey={['project-instructions', project.id]}
      load={(signal) => api.projectInstructions(project.id, signal)}
      save={(text) => api.saveProjectInstructions(project.id, text)}
      onClose={onClose}
    />
  );
}
